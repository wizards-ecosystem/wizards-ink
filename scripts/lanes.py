"""Report and check the lane assignment that lets contributors work at once.

The report answers one question for a contributor: which roadmap rows can start
right now, and which paths may this lane write. The check answers the owner's:
is every ready row accounted for, and does any two lanes claim the same path.

A `Depends on` edge is a start edge, or a hold edge when marked `(hold)`
(ADR-0149). A row is ready when it is `open` and every start edge names a `held`
row; it may be declared only when every edge does. Both are one-step questions,
never a graph search, because `records.rs` refuses a held row with any edge that
is not held. That test owns the dependency graph; this tool owns the assignment
over it. If this file ever needs a transitive closure, the two have become one
mechanism and one must go.

A pass establishes the assignment only. It grants nothing: a task contract, with
its exact paths and the digest the owner recorded, is what a review enforces.
"""

from __future__ import annotations

import argparse
import functools
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

from check_change_contract import invalid_path_reason

ROOT = Path(__file__).resolve().parent.parent
REGISTRY = "docs/lanes.md"
ROADMAP = "ROADMAP.md"

LANE_COLUMNS = ("Lane", "Owns", "Rows", "Holds", "Exit")
SURFACE_COLUMNS = ("Surface", "Path", "Why shared", "Held by", "For")
PARKED_COLUMNS = ("Rows", "Why parked")
RESERVED_COLUMNS = ("Path", "Why reserved")

FREE = "free"
HOLD = " (hold)"
LANE_ID = "abcdefghijklmnopqrstuvwxyz0123456789-"


class RegistryError(Exception):
    """The registry or the roadmap could not be read as data."""


@dataclass(frozen=True)
class Row:
    status: str
    starts_after: frozenset[str]
    holds_after: frozenset[str]


@dataclass(frozen=True)
class Lane:
    name: str
    owns: tuple[str, ...]
    rows: tuple[str, ...]
    holds: tuple[str, ...]
    exit: str


@dataclass(frozen=True)
class Surface:
    name: str
    path: str
    held_by: str
    serves: str


@dataclass(frozen=True)
class Registry:
    lanes: dict[str, Lane]
    surfaces: dict[str, Surface]
    parked: tuple[tuple[tuple[str, ...], str], ...]
    reserved: tuple[str, ...]


def cells(line: str) -> list[str]:
    return [cell.strip() for cell in line.strip().strip("|").split(" | ")]


def table(text: str, columns: tuple[str, ...]) -> list[list[str]]:
    """The rows under the one table whose header is exactly these columns."""
    header = "| " + " | ".join(columns) + " |"
    lines = text.split("\n")
    if lines.count(header) != 1:
        raise RegistryError(f"expected exactly one table headed {header!r}")
    start = lines.index(header)
    if not lines[start + 1].startswith("| ---"):
        raise RegistryError(f"the table headed {columns[0]!r} has no separator")
    rows = []
    for line in lines[start + 2 :]:
        if not line.startswith("| "):
            break
        row = cells(line)
        if len(row) != len(columns):
            raise RegistryError(f"{len(row)} cells, expected {len(columns)}: {line}")
        rows.append(row)
    if not rows:
        raise RegistryError(f"the table headed {columns[0]!r} is empty")
    return rows


def ids(cell: str) -> tuple[str, ...]:
    return tuple(part.strip() for part in cell.split(",") if part.strip())


def words(cell: str) -> tuple[str, ...]:
    return tuple(cell.split())


def edges(cell: str) -> tuple[frozenset[str], frozenset[str]]:
    """The start and hold edges of one `Depends on` cell."""
    starts, holds = set(), set()
    for edge in ids(cell):
        name = edge.removesuffix(HOLD)
        digits = name.removeprefix("G-")
        if len(digits) != 3 or not digits.isdigit() or not digits.isascii():
            raise RegistryError(f"{edge!r} is neither a row id nor one marked (hold)")
        (holds if edge.endswith(HOLD) else starts).add(name)
    return frozenset(starts), frozenset(holds)


def read_roadmap(text: str) -> dict[str, Row]:
    rows: dict[str, Row] = {}
    milestone_items: dict[str, list[str]] = {}
    milestone = None
    for line in text.split("\n"):
        if line.startswith("### M"):
            milestone = f"M{line[5]}"
            continue
        if not line.startswith("| G-"):
            continue
        field = cells(line)
        if len(field) != 6:
            raise RegistryError(f"{len(field)} fields, expected six: {line}")
        identifier, status, depends = field[0], field[1], field[3]
        if status not in ("held", "open"):
            raise RegistryError(f"{identifier} carries an unknown status {status!r}")
        if depends == "none":
            starts, holds = frozenset(), frozenset()
        elif depends == "every M1 and M2 item":
            starts = frozenset(milestone_items.get("M1", []) + milestone_items.get("M2", []))
            holds = frozenset()
        else:
            starts, holds = edges(depends)
        if identifier in rows:
            raise RegistryError(f"{identifier} appears twice in the roadmap")
        rows[identifier] = Row(status, starts, holds)
        if milestone:
            milestone_items.setdefault(milestone, []).append(identifier)
    if not rows:
        raise RegistryError("the roadmap has no milestone rows")
    return rows


def read_registry(text: str) -> Registry:
    lanes = {}
    for name, owns, rows, holds, exit_condition in table(text, LANE_COLUMNS):
        if name in lanes:
            raise RegistryError(f"lane {name} is declared twice")
        lanes[name] = Lane(
            name,
            words(owns),
            ids(rows),
            () if holds == "none" else words(holds),
            exit_condition,
        )
    surfaces = {}
    for name, path, _why, held_by, serves in table(text, SURFACE_COLUMNS):
        if name in surfaces:
            raise RegistryError(f"surface {name} is declared twice")
        surfaces[name] = Surface(name, path, held_by, serves)
    parked = tuple((ids(row[0]), row[1]) for row in table(text, PARKED_COLUMNS))
    reserved = tuple(row[0] for row in table(text, RESERVED_COLUMNS))
    return Registry(lanes, surfaces, parked, reserved)


def covers(prefix: str, path: str) -> bool:
    """Directory prefixes match on a segment boundary, never inside a name."""
    return path.startswith(prefix) if prefix.endswith("/") else path == prefix


def overlap(one: str, other: str) -> bool:
    return one == other or covers(one, other) or covers(other, one)


def path_defect(prefix: str, root: Path) -> str | None:
    if prefix.endswith("/"):
        reason = invalid_path_reason(prefix[:-1])
        kind = "directory"
    else:
        reason = invalid_path_reason(prefix)
        kind = "file"
    if reason:
        return f"{prefix} is not a usable path: {reason}"
    target = root / prefix
    if kind == "directory" and not target.is_dir():
        return f"{prefix} is not a directory in this tree"
    if kind == "file" and not target.is_file():
        return f"{prefix} is not a file in this tree"
    return None


def ready_rows(rows: dict[str, Row]) -> list[str]:
    return [
        name
        for name, row in rows.items()
        if row.status == "open"
        and all(rows[dependency].status == "held" for dependency in row.starts_after)
    ]


def unmet(name: str, rows: dict[str, Row], *, hold: bool = False) -> list[str]:
    """The start edges, or with `hold` the hold edges, that name a row not yet held."""
    row = rows[name]
    return sorted(
        dependency
        for dependency in (row.holds_after if hold else row.starts_after)
        if rows[dependency].status != "held"
    )


def defects(rows: dict[str, Row], registry: Registry, root: Path) -> list[str]:
    found: list[str] = []
    lanes = registry.lanes
    reserved = registry.reserved

    for prefix in reserved:
        if defect := path_defect(prefix, root):
            found.append(f"reserved path {defect}")

    claimed: list[tuple[str, str]] = []
    for lane in lanes.values():
        if not lane.name or any(c not in LANE_ID for c in lane.name):
            found.append(f"lane {lane.name!r} is not a lowercase identifier")
        if not lane.rows:
            found.append(f"lane {lane.name} holds paths for no row")
        if not lane.exit or "TBD" in lane.exit:
            found.append(f"lane {lane.name} has no exit condition")
        for prefix in lane.owns:
            if defect := path_defect(prefix, root):
                found.append(f"lane {lane.name} owns a path that {defect}")
            if any(overlap(prefix, other) for other in reserved):
                found.append(f"lane {lane.name} owns the reserved path {prefix}")
            claimed.append((prefix, lane.name))

    for index, (prefix, lane) in enumerate(claimed):
        for other, other_lane in claimed[index + 1 :]:
            if lane != other_lane and overlap(prefix, other):
                found.append(
                    f"lanes {lane} and {other_lane} both claim {prefix} and {other}"
                )

    seen_paths: dict[str, str] = {}
    for surface in registry.surfaces.values():
        if defect := path_defect(surface.path, root):
            found.append(f"surface {surface.name} names a path that {defect}")
        if surface.path in seen_paths:
            found.append(
                f"surfaces {seen_paths[surface.path]} and {surface.name} share a path"
            )
        seen_paths[surface.path] = surface.name
        inside = any(
            overlap(surface.path, prefix)
            for lane in lanes.values()
            for prefix in lane.owns
        )
        if surface.held_by == FREE:
            if surface.serves != "-":
                found.append(f"surface {surface.name} is free but names a row")
            if not inside:
                found.append(
                    f"surface {surface.name} is free and outside every lane, so it grants nothing"
                )
            continue
        if surface.held_by not in lanes:
            found.append(f"surface {surface.name} is held by unknown lane {surface.held_by}")
            continue
        holder = lanes[surface.held_by]
        if surface.name not in holder.holds:
            found.append(f"lane {holder.name} does not list the surface {surface.name}")
        if surface.serves not in holder.rows:
            found.append(
                f"surface {surface.name} serves {surface.serves}, which lane"
                f" {holder.name} is not working"
            )

    for lane in lanes.values():
        for name in lane.holds:
            if name not in registry.surfaces:
                found.append(f"lane {lane.name} holds unknown surface {name}")
            elif registry.surfaces[name].held_by != lane.name:
                found.append(f"lane {lane.name} claims a surface it does not hold: {name}")

    ready = set(ready_rows(rows))
    assigned: dict[str, str] = {}
    for lane in lanes.values():
        for name in lane.rows:
            if name not in rows:
                found.append(f"lane {lane.name} works {name}, which has no roadmap row")
                continue
            if name in assigned:
                found.append(f"{name} is assigned to both {assigned[name]} and {lane.name}")
            assigned[name] = lane.name
            if rows[name].status == "held":
                found.append(f"{name} is held and still assigned to {lane.name}")
            elif name not in ready:
                found.append(
                    f"{name} is assigned to {lane.name} but waits on"
                    f" {', '.join(unmet(name, rows))}"
                )

    parked: dict[str, int] = {}
    for group, _reason in registry.parked:
        for name in group:
            if name not in rows:
                found.append(f"parked {name} has no roadmap row")
                continue
            if name in parked:
                found.append(f"{name} is parked twice")
            parked[name] = 1
            if name in assigned:
                found.append(f"{name} is parked and assigned to {assigned[name]}")
            elif name not in ready:
                found.append(f"{name} is parked but is not ready to start")

    for name in sorted(ready):
        if name not in assigned and name not in parked:
            found.append(f"{name} is ready and neither assigned nor parked")

    return found


@functools.cache
def tracked(root: Path) -> tuple[str, ...]:
    """The tracked files, read once: the report asks for every lane in turn."""
    result = subprocess.run(
        ["git", "-C", str(root), "ls-files", "-z"],
        capture_output=True,
        check=True,
    )
    return tuple(name for name in result.stdout.decode("utf-8").split("\0") if name)


def grant(registry: Registry, lane: Lane, root: Path) -> list[str]:
    mine = [s.path for s in registry.surfaces.values() if s.held_by == lane.name]
    theirs = [s.path for s in registry.surfaces.values() if s.held_by != lane.name]
    granted = []
    for path in tracked(root):
        if any(covers(prefix, path) for prefix in registry.reserved):
            continue
        if any(covers(prefix, path) for prefix in mine):
            granted.append(path)
            continue
        if any(covers(prefix, path) for prefix in theirs):
            continue
        if any(covers(prefix, path) for prefix in lane.owns):
            granted.append(path)
    return sorted(granted)


def coverage(registry: Registry, lane: str, path: str) -> tuple[bool, str]:
    """Whether a contract for this lane may name this path, existing or not.

    A grant listing shows tracked files, so it cannot answer for a file the task
    creates. This answers from the prefixes, which is the question the owner has
    when writing `allowedPaths`.
    """
    if any(covers(prefix, path) for prefix in registry.reserved):
        return False, "reserved: only the owner changes it"
    for surface in registry.surfaces.values():
        if covers(surface.path, path) or covers(path, surface.path):
            if surface.held_by == lane:
                return True, f"held as the surface {surface.name}"
            return False, f"the surface {surface.name} is held by {surface.held_by}"
    for other in registry.lanes.values():
        if any(covers(prefix, path) for prefix in other.owns):
            if other.name == lane:
                return True, "inside the lane"
            return False, f"inside the lane {other.name}"
    return False, "in no lane: ask the owner to grant it in the contract"


def report(rows: dict[str, Row], registry: Registry, root: Path) -> str:
    ready = ready_rows(rows)
    assigned = {name: lane.name for lane in registry.lanes.values() for name in lane.rows}
    parked = [name for group, _ in registry.parked for name in group]
    loose = [name for name in ready if name not in assigned and name not in parked]

    lines = [f"ready and unassigned: {', '.join(loose) if loose else 'none'}", ""]
    for lane in registry.lanes.values():
        holds = ", ".join(
            f"{name} ({registry.surfaces[name].serves})"
            for name in lane.holds
            if name in registry.surfaces
        )
        lines.append(
            f"{lane.name:<12}  rows {', '.join(lane.rows):<16}"
            f"  holds {holds if holds else 'none'}"
        )
        paths = grant(registry, lane, root)
        shown = "  ".join(paths[:3])
        lines.append(f"{'':<12}  {shown}  ... ({len(paths)} paths)")
        lines.append(f"{'':<12}  exit: {lane.exit}")
        for name in lane.rows:
            if name in rows and (waiting := unmet(name, rows, hold=True)):
                lines.append(f"{'':<12}  {name} holds after {', '.join(waiting)}")
        lines.append("")

    lines.append(f"parked ({len(parked)})")
    for group, reason in registry.parked:
        lines.append(f"  {', '.join(group):<24}{reason}")
    lines.append("")

    blocked = [
        name for name, row in rows.items() if row.status == "open" and name not in ready
    ]
    lines.append(f"blocked ({len(blocked)})")
    for name in blocked:
        lines.append(f"  {name}  waits on {', '.join(unmet(name, rows))}")
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="gate the assignment")
    parser.add_argument("--lane", help="print one lane's candidate paths")
    parser.add_argument(
        "--covers",
        nargs=2,
        metavar=("LANE", "PATH"),
        help="say whether a contract for LANE may name PATH",
    )
    parser.add_argument("--root", default=str(ROOT), help="repository root")
    arguments = parser.parse_args(argv)
    root = Path(arguments.root)

    try:
        rows = read_roadmap((root / ROADMAP).read_text(encoding="utf-8"))
        registry = read_registry((root / REGISTRY).read_text(encoding="utf-8"))
    except (OSError, RegistryError) as error:
        print(f"lanes: {error}", file=sys.stderr)
        return 2

    if arguments.covers:
        lane, path = arguments.covers
        if lane not in registry.lanes:
            print(f"lanes: no lane {lane}", file=sys.stderr)
            return 2
        allowed, reason = coverage(registry, lane, path)
        print(f"{'yes' if allowed else 'no'}: {reason}")
        return 0 if allowed else 1

    if arguments.lane:
        lane = registry.lanes.get(arguments.lane)
        if lane is None:
            print(f"lanes: no lane {arguments.lane}", file=sys.stderr)
            return 2
        print("\n".join(grant(registry, lane, root)))
        return 0

    found = defects(rows, registry, root)
    if arguments.check:
        for defect in found:
            print(f"lanes: {defect}", file=sys.stderr)
        return 1 if found else 0
    if found:
        for defect in found:
            print(f"lanes: {defect}", file=sys.stderr)
        return 1
    print(report(rows, registry, root))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
