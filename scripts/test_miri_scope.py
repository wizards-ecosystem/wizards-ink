import io
import unittest
from contextlib import contextmanager, redirect_stderr, redirect_stdout
from pathlib import Path
from tempfile import TemporaryDirectory

import miri_scope
from miri_scope import (
    ITEM,
    HOST_LOADER,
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

HOST = """\
fn open(path: *const u8) -> *mut u8 {
    // SAFETY: host-loader: the path is NUL-terminated.
    unsafe { dlopen(path) }
}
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
                "check::types::unifier::tests::"
                "controlled_unification_preserves_left_to_right_parent_mismatch_and_probe_isolation",
                "native::continuation::",
                "native::helpers::tests::",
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
        publications = {
            "crates/wizc/src/native.rs": ["entry: unsafe {"],
            "crates/wizc/src/native/aggregates.rs": [
                "unsafe { self.entries.set_len(len) };",
                "unsafe { nodes.set_len(len) };",
                "unsafe { values.set_len(len) };",
            ],
            "crates/wizc/src/native/helpers.rs": [],
            "crates/wizc/src/native/state.rs": ["unsafe {"],
        }
        for relative, expected in publications.items():
            with self.subTest(file=relative):
                self.assertIn(relative, miri_scope.FILES)
                source = (miri_scope.ROOT / relative).read_text(encoding="utf-8")
                lines = source.splitlines()
                jit = [
                    lines[site.first - 1].strip()
                    for site in unsafe_sites(source)
                    if site.kind == "block" and (miri_scope.exempt_mark(lines, site) == JIT_ONLY)
                ]
                self.assertEqual(jit, expected)


class ContinuationTests(unittest.TestCase):
    def setUp(self):
        self.relative = "crates/wizc/src/native/continuation.rs"
        self.source = (miri_scope.ROOT / self.relative).read_text(encoding="utf-8")
        identities = [
            ("window end", "", "state.machine_end = unsafe {", True),
            ("compiled entry", "", "unsafe { (compiled.entry)", True),
            ("window copy", "", "let slots = unsafe {", False),
            (
                "spawn state",
                'pub(super) unsafe extern "C" fn start_task(',
                "let Some(state) = (unsafe {",
                False,
            ),
            (
                "staging state",
                'pub(super) unsafe extern "C" fn stage_call(',
                "let Some(state) = (unsafe {",
                False,
            ),
        ]
        self.identities = {}
        for name, anchor, statement, exempt in identities:
            offset = self.source.index(statement, self.source.index(anchor))
            line = self.source.count("\n", 0, offset) + 1
            self.identities[line] = (name, exempt)
        self.host_lines = [line for line, (_, exempt) in self.identities.items() if not exempt]

    def counts(self):
        records = {}
        for relative in miri_scope.FILES:
            source = (miri_scope.ROOT / relative).read_text(encoding="utf-8")
            lines = source.splitlines()
            records[str(miri_scope.ROOT / relative)] = {
                site.first: 0 if (miri_scope.exempt_mark(lines, site) == JIT_ONLY) else 1
                for site in unsafe_sites(source)
                if site.kind == "block"
            }
        return records

    def rows(self, records):
        with TemporaryDirectory() as directory:
            report = Path(directory) / "synthetic.lcov"
            report.write_text(lcov(records), encoding="utf-8")
            return check(report, miri_scope.ROOT, miri_scope.FILES)

    def test_actual_sites_are_three_required_host_blocks_and_two_entry_contexts(self):
        self.assertIn(self.relative, miri_scope.FILES)
        sites = unsafe_sites(self.source)
        self.assertEqual(len(self.identities), 5)
        self.assertEqual([(site.kind, site.first, site.last) for site in sites], [
            ("block", line, line) for line in self.identities
        ])
        lines = self.source.splitlines()
        for site in sites:
            name, exempt = self.identities[site.first]
            with self.subTest(site=name):
                self.assertEqual((miri_scope.exempt_mark(lines, site) == JIT_ONLY), exempt)

    def test_positive_host_reach_lists_both_unreached_compiled_entry_exemptions(self):
        rows = self.rows(self.counts())
        self.assertTrue(holds(rows))
        continuation = [row for row in rows if row.file == self.relative]
        self.assertEqual(len(continuation), 5)
        for row in continuation:
            _, exempt = self.identities[row.site.first]
            self.assertEqual(row.status, f"{JIT_ONLY}, {UNREACHED}" if exempt else REACHED)
        text = render(rows)
        self.assertIn("JIT-only blocks, listed and not required: 7", text)
        for row in continuation:
            if self.identities[row.site.first][1]:
                self.assertIn(f"jit-only: {self.relative}:{row.site.first}-{row.site.last}", text)

    def test_each_host_block_zero_or_uncounted_refuses_with_all_other_files_reached(self):
        for line in self.host_lines:
            for status in (UNREACHED, UNCOUNTED):
                with self.subTest(site=self.identities[line][0], status=status):
                    records = self.counts()
                    counts = records[str(miri_scope.ROOT / self.relative)]
                    if status == UNREACHED:
                        counts[line] = 0
                    else:
                        del counts[line]
                    rows = self.rows(records)
                    self.assertFalse(holds(rows))
                    failed = [row for row in rows if row.status not in (REACHED, ITEM)
                              and not miri_scope.exempt(row)]
                    self.assertEqual([(row.file, row.site.first, row.status) for row in failed],
                                     [(self.relative, line, status)])
                    self.assertIn(f"unreached: {self.relative}:{line}-{line} ({status})", render(rows))

    def test_an_omitted_continuation_refuses_even_when_all_old_files_are_covered(self):
        records = self.counts()
        records.pop(str(miri_scope.ROOT / self.relative), None)
        rows = self.rows(records)
        self.assertFalse(holds(rows))
        failed = [row for row in rows if row.status not in (REACHED, ITEM)
                  and not miri_scope.exempt(row)]
        self.assertEqual([(row.file, row.site.first, row.status) for row in failed],
                         [(self.relative, line, MISSING) for line in self.host_lines])
        for line in self.host_lines:
            with self.subTest(site=self.identities[line][0]):
                self.assertIn(f"unreached: {self.relative}:{line}-{line} ({MISSING})", render(rows))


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

    def test_a_host_loader_block_is_listed_under_its_own_heading_and_not_required(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "src").mkdir()
            (root / "src" / "load.rs").write_text(HOST, encoding="utf-8")
            report = root / "scope.lcov"
            report.write_text(lcov({str(root / "src" / "load.rs"): {3: 0}}), encoding="utf-8")
            rows = check(report, root, ("src/load.rs",))
            self.assertEqual([row.status for row in rows], [f"{HOST_LOADER}, unreached"])
            self.assertTrue(holds(rows))
            text = render(rows)
            self.assertIn("host-loader blocks, listed and not required: 1", text)
            self.assertIn("host-loader: src/load.rs:3-3 (host-loader, unreached)", text)
            self.assertNotIn("JIT-only blocks", text)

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
