"""The scheduled Miri job's interpreter scope, and the coverage gate that keeps it honest.

Miri runs a measured set rather than every `interp::` test: every `interp::heap::` test
plus the two tests outside the heap that reach the remaining unsafe blocks the
interpreter and the compiler's own allocator execute. `--filters` prints the libtest
arguments that select that set, one per line, so the workflow's coverage run, its Miri
run and a local run all read the same list. Every test the crate marks
`cfg_attr(miri, ignore)` is skipped by name in that list, so the native coverage run
measures exactly the tests Miri executes rather than crediting a child process Miri
never spawns.

`--check <lcov>` reads a native `cargo llvm-cov --lcov` report of the same set and fails
when an `unsafe` block in a file under the gate is reached by no test in the set. A
block counts as reached when any line from its `unsafe` keyword to its closing brace
has a nonzero count. An `unsafe impl` item has no body to execute, so it is listed but
never required.
"""

from __future__ import annotations

import argparse
import re
import sys
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

TESTS = (
    "interp::heap::",
    "interp::value::tests::list_window_laws_ignore_hidden_storage_and_handle_aliasing",
    "check::types::unifier_tests::"
    "controlled_unification_preserves_left_to_right_parent_mismatch_and_probe_isolation",
)
# The last three compile and run a Wizzy program, which costs a third of a second
# natively and more than the whole job under Miri; the research record of 2026-09-22
# retains the measurement.
SKIPPED = (
    "every_recursive_heap_payload_drops_iteratively_on_a_small_stack",
    "a_thousand_loads_in_one_machine_publish_once_and_consult_the_root_once",
    "cancelled_and_panicking_machines_leave_literal_counts_alone",
    "sixty_four_threads_and_sixty_four_machines_share_one_node_per_text",
)
FILES = (
    "crates/wizc/src/interp/heap.rs",
    "crates/wizc/src/interp/value.rs",
    "crates/wizc/src/compiler_control/allocation.rs",
    "crates/wizc/src/check/types/unify.rs",
)

SOURCES = "crates/wizc/src"

TOKEN = re.compile(r"""//|/\*|"|'|(?<![A-Za-z0-9_])b?r#*(?=")""")
MIRI_IGNORED = re.compile(r"#\[cfg_attr\(miri,\s*ignore[^)]*\)\]\s*(?:#\[[^\]]*\]\s*)*fn\s+(\w+)")
BLOCK = re.compile(r"\bunsafe\s*\{")
IMPL = re.compile(r"\bunsafe\s+impl\b")

REACHED = "reached"
UNREACHED = "unreached"
UNCOUNTED = "no counted lines"
MISSING = "file not in report"
ITEM = "not executable"


class SourceError(Exception):
    """An `unsafe` block never closes, or a report cannot be read as lcov."""


def miri_ignored_tests(root: Path) -> list[str]:
    """Every test under the crate that Miri ignores by attribute."""
    names = set()
    for path in sorted((root / SOURCES).rglob("*.rs")):
        text = masked(path.read_text(encoding="utf-8"))
        names.update(MIRI_IGNORED.findall(text))
    return sorted(names)


def filters(root: Path = ROOT) -> list[str]:
    arguments = list(TESTS)
    for name in list(SKIPPED) + miri_ignored_tests(root):
        arguments += ["--skip", name]
    return arguments


def masked(source: str) -> str:
    """The source with comments and literal contents blanked, lengths and newlines kept."""
    out = list(source)
    length = len(source)

    def blank(start: int, stop: int) -> None:
        for at in range(start, stop):
            if out[at] != "\n":
                out[at] = " "

    index = 0
    while (token := TOKEN.search(source, index)) is not None:
        index = token.start()
        text = token.group()
        if text == "//":
            stop = source.find("\n", index)
            stop = length if stop < 0 else stop
            blank(index, stop)
            index = stop
        elif text == "/*":
            depth = 0
            at = index
            while at < length:
                if source.startswith("/*", at):
                    depth += 1
                    at += 2
                elif source.startswith("*/", at):
                    depth -= 1
                    at += 2
                    if depth == 0:
                        break
                else:
                    at += 1
            blank(index, at)
            index = at
        elif text == '"':
            at = index + 1
            while at < length and source[at] != '"':
                at += 2 if source[at] == "\\" else 1
            blank(index + 1, min(at, length))
            index = at + 1
        elif text == "'":
            if source.startswith("\\", index + 1):
                if source[index + 2 : index + 3] in ("'", "\\"):
                    stop = index + 3
                else:
                    stop = source.find("'", index + 3)
                stop = length if stop < 0 else stop
                blank(index + 1, stop)
                index = stop + 1
            elif source[index + 2 : index + 3] == "'":
                blank(index + 1, index + 2)
                index += 3
            else:
                index += 1
        else:
            closing = '"' + "#" * text.count("#")
            start = token.end() + 1
            stop = source.find(closing, start)
            stop = length if stop < 0 else stop
            blank(start, stop)
            index = stop + len(closing)
    return "".join(out)


@dataclass(frozen=True)
class Site:
    kind: str
    first: int
    last: int


def unsafe_sites(source: str) -> list[Site]:
    """Every `unsafe {` block and `unsafe impl` item, in source order."""
    text = masked(source)
    sites = []
    for match in IMPL.finditer(text):
        line = text.count("\n", 0, match.start()) + 1
        sites.append(Site("impl", line, line))
    for match in BLOCK.finditer(text):
        depth = 0
        for at in range(match.end() - 1, len(text)):
            if text[at] == "{":
                depth += 1
            elif text[at] == "}":
                depth -= 1
                if depth == 0:
                    break
        else:
            line = text.count("\n", 0, match.start()) + 1
            raise SourceError(f"the unsafe block opened on line {line} never closes")
        first = text.count("\n", 0, match.start()) + 1
        last = text.count("\n", 0, at) + 1
        sites.append(Site("block", first, last))
    return sorted(sites, key=lambda site: site.first)


def line_counts(lcov: str) -> dict[str, dict[int, int]]:
    """Execution counts per line for every source file in an lcov report."""
    counts: dict[str, dict[int, int]] = {}
    current = None
    for number, line in enumerate(lcov.splitlines(), start=1):
        if line.startswith("SF:"):
            current = line[3:].replace("\\", "/")
            counts.setdefault(current, {})
        elif line.startswith("DA:"):
            if current is None:
                raise SourceError(f"line {number}: DA record before any SF record")
            fields = line[3:].split(",")
            try:
                at, hits = int(fields[0]), int(fields[1])
            except (IndexError, ValueError):
                raise SourceError(f"line {number}: malformed DA record {line!r}") from None
            counts[current][at] = counts[current].get(at, 0) + hits
        elif line == "end_of_record":
            current = None
    return counts


def counts_for(counts: dict[str, dict[int, int]], relative: str) -> dict[int, int] | None:
    for name, lines in counts.items():
        if name == relative or name.endswith("/" + relative):
            return lines
    return None


@dataclass(frozen=True)
class Row:
    file: str
    site: Site
    status: str


def check(lcov: Path, root: Path, files: tuple[str, ...]) -> list[Row]:
    counts = line_counts(lcov.read_text(encoding="utf-8"))
    rows = []
    for relative in files:
        source = (root / relative).read_text(encoding="utf-8")
        lines = counts_for(counts, relative)
        for site in unsafe_sites(source):
            if site.kind == "impl":
                status = ITEM
            elif lines is None:
                status = MISSING
            else:
                measured = [lines[at] for at in range(site.first, site.last + 1) if at in lines]
                if not measured:
                    status = UNCOUNTED
                elif any(hits > 0 for hits in measured):
                    status = REACHED
                else:
                    status = UNREACHED
            rows.append(Row(relative, site, status))
    return rows


def holds(rows: list[Row]) -> bool:
    return all(row.status in (REACHED, ITEM) for row in rows)


def render(rows: list[Row]) -> str:
    lines = []
    for row in rows:
        span = f"{row.site.first}-{row.site.last}" if row.site.kind == "block" else str(row.site.first)
        lines.append(f"{row.file}:{span} {row.site.kind} {row.status}")
    blocks = [row for row in rows if row.site.kind == "block"]
    reached = sum(row.status == REACHED for row in blocks)
    items = sum(row.site.kind == "impl" for row in rows)
    lines.append(f"{reached} of {len(blocks)} unsafe blocks reached; {items} unsafe impl items listed")
    for row in blocks:
        if row.status != REACHED:
            lines.append(f"unreached: {row.file}:{row.site.first}-{row.site.last} ({row.status})")
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--filters", action="store_true", help="print the libtest filter arguments")
    group.add_argument("--check", metavar="LCOV", help="gate an lcov report of the scoped set")
    arguments = parser.parse_args(argv)
    if arguments.filters:
        print("\n".join(filters()))
        return 0
    try:
        rows = check(Path(arguments.check), ROOT, FILES)
    except (OSError, SourceError) as error:
        print(f"miri_scope: {error}", file=sys.stderr)
        return 2
    print(render(rows))
    return 0 if holds(rows) else 1


if __name__ == "__main__":
    raise SystemExit(main())
