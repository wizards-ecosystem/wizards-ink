"""Draft and apply one declaration that holds several roadmap rows (ADR-0148).

`draft` checks that every named row is open and that every edge it depends on, hold
edges included (ADR-0149), is held or in the batch, that the revision is on this branch, and that each evidence manifest passed at that revision
with every digest intact. It copies the evidence reports (not the logs) into a bundle
directory outside the tree (ADR-0174) and writes the full record there, with per-row
acceptance and limitations whose judgment cells read FILL.

`apply` refuses while any FILL remains, then sets each row `held` in ROADMAP.md with a
link to the milestone's page in `docs/declarations/`, and adds to that page a section that
identifies the record by its tag link and digest. It changes nothing unless every check
passes. Only the owner, or the release delegate ADR-0167 names for M1 and ADR-0200 names
for M2, declares; this writes what the declarer decided.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import shutil
import subprocess
import sys
from datetime import date as Date
from pathlib import Path

import lanes

ROOT = Path(__file__).resolve().parent.parent
DECLARATIONS = "docs/declarations"
ADR = "../docs/decisions/0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md"
FILL = "FILL"
PAGE = re.compile(r"m\d+\Z")
TAG = re.compile(r"evidence-[A-Za-z0-9._-]+\Z")
BLOB = "https://github.com/wizards-ecosystem/wizards-ink/blob"
PREAMBLE = """# {title} declaration

This page identifies declarations; their records bind them. A row is held only as its record states,
so read the row's acceptance and limitations there before relying on it. [STATUS.md](../../STATUS.md)
states current limitations.
"""
SECTION = "\n## Held at `"
ROW_ID = re.compile(r"G-\d{3}")
LINK = re.compile(r"\]\(([^)\s]+)\)")


class DeclareError(Exception):
    """The declaration cannot be made as asked; nothing was written."""


def git(root: Path, *args: str) -> str:
    done = subprocess.run(["git", *args], cwd=root, capture_output=True, text=True)
    if done.returncode != 0:
        raise DeclareError(f"git {' '.join(args)}: {done.stderr.strip()}")
    return done.stdout.strip()


def read(path: Path) -> str:
    return path.read_bytes().decode("utf-8")


def write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(text.encode("utf-8"))


def roadmap_rows(text: str) -> dict[str, tuple[int, list[str]]]:
    rows = {}
    for number, line in enumerate(text.split("\n")):
        if line.startswith("| G-"):
            fields = lanes.cells(line)
            rows[fields[0]] = (number, fields)
    return rows


def milestone_rows(text: str, milestone: str) -> set[str]:
    rows, inside = set(), False
    for line in text.split("\n"):
        if line.startswith("### "):
            inside = line.startswith(f"### {milestone}:")
        elif inside and line.startswith("| G-"):
            rows.add(lanes.cells(line)[0])
    return rows


def readiness_defects(batch: list[str], roadmap: str) -> list[str]:
    try:
        statuses = lanes.read_roadmap(roadmap)
    except lanes.RegistryError as error:
        return [str(error)]
    defects = []
    for row in batch:
        if row not in statuses:
            defects.append(f"{row} is not a roadmap row")
        elif statuses[row].status != "open":
            defects.append(f"{row} is already {statuses[row].status}")
        else:
            for dependency in sorted(statuses[row].starts_after | statuses[row].holds_after):
                held = statuses.get(dependency) and statuses[dependency].status == "held"
                if not held and dependency not in batch:
                    defects.append(f"{row} depends on {dependency}, which is not held")
    return defects


def resolve_revision(root: Path, reference: str) -> str:
    revision = git(root, "rev-parse", "--verify", f"{reference}^{{commit}}")
    done = subprocess.run(
        ["git", "merge-base", "--is-ancestor", revision, "HEAD"], cwd=root, capture_output=True
    )
    if done.returncode != 0:
        raise DeclareError(f"{revision} is not an ancestor of HEAD")
    return revision


def verified_manifest(directory: Path, revision: str) -> dict:
    path = directory / "manifest.json"
    try:
        manifest = json.loads(read(path))
    except (OSError, ValueError) as error:
        raise DeclareError(f"{path}: {error}") from error
    if manifest.get("revision") != revision:
        raise DeclareError(f"{path} binds {manifest.get('revision')}, not {revision}")
    if manifest.get("status") != "pass":
        raise DeclareError(f"{path} records status {manifest.get('status')!r}, not 'pass'")
    for name, digest in manifest.get("files", {}).items():
        file = directory / name
        if not file.is_file() or hashlib.sha256(file.read_bytes()).hexdigest() != digest:
            raise DeclareError(f"{file} is missing or does not match its digest")
    return manifest


def relink(text: str) -> str:
    """Rewrite a roadmap cell's links so they resolve from the record's place at the tag, `evidence/`."""

    def fix(match: re.Match) -> str:
        target = match.group(1)
        if target.startswith(("http://", "https://", "mailto:")):
            return match.group(0)
        if target.startswith("#"):
            return f"](../ROADMAP.md{target})"
        return f"](../{target})"

    return LINK.sub(fix, text)


def listed(rows: list[str]) -> str:
    return rows[0] if len(rows) == 1 else f"{', '.join(rows[:-1])} and {rows[-1]}"


DELEGATIONS = {
    "M1": "0167-the-integrator-declares-m1-rows-as-release-delegate.md",
    "M2": "0200-the-integrator-declares-m2-on-what-a-tier-runs.md",
}
ACCEPTANCE = {
    "owner": "",
    "release-delegate": " The delegate accepts responsibility for it, and the owner may reopen it.",
}


def named(declarer: str, milestone: str | None, decisions: str) -> str:
    if declarer == "owner":
        return "The owner"
    record = DELEGATIONS[milestone]
    return f"The release delegate named under [ADR-{record[:4]}]({decisions}/{record})"


def milestone_of(batch: list[str], roadmap: str) -> str | None:
    for milestone in DELEGATIONS:
        if set(batch) <= milestone_rows(roadmap, milestone):
            return milestone
    return None


def scope_defects(batch: list[str], roadmap: str, declarer: str) -> list[str]:
    if declarer == "owner" or milestone_of(batch, roadmap):
        return []
    return [f"the {declarer} declares the rows of one of {listed(sorted(DELEGATIONS))} at a time, and {listed(batch)} is not that"]


def declarer_of(text: str) -> str:
    if "The owner declared " in text:
        return "owner"
    if "The release delegate named under " in text:
        return "release-delegate"
    raise DeclareError("the record names no declarer")


def outside_tree_defect(root: Path, bundle: Path) -> str | None:
    resolved, tree = bundle.resolve(), root.resolve()
    if resolved == tree or tree in resolved.parents:
        return f"the bundle {bundle} is inside the tree; evidence lives outside it (ADR-0174)"
    return None


def draft(
    root: Path,
    batch: list[str],
    reference: str,
    evidence: list[Path],
    day: str,
    page: str,
    bundle: Path,
    declarer: str = "owner",
) -> Path:
    if not PAGE.match(page):
        raise DeclareError(f"{page} is not a milestone page such as m2")
    outside = outside_tree_defect(root, bundle)
    if outside:
        raise DeclareError(outside)
    batch = sorted(set(batch))
    roadmap = read(root / "ROADMAP.md")
    defects = readiness_defects(batch, roadmap) + scope_defects(batch, roadmap, declarer)
    if defects:
        raise DeclareError("\n".join(defects))
    who = named(declarer, milestone_of(batch, roadmap), "../docs/decisions")
    revision = resolve_revision(root, reference)
    short = revision[:7]
    manifests = [(directory, verified_manifest(directory, revision)) for directory in evidence]
    page_path = root / DECLARATIONS / f"{page}.md"
    if page_path.exists() and f"{SECTION}{short}`" in read(page_path):
        raise DeclareError(f"{page_path} already declares {short}")
    record = bundle / f"{page}-{short}.md"
    if record.exists():
        raise DeclareError(f"{record} already exists")
    targets = []
    for _, manifest in manifests:
        kind = manifest.get("kind", "evidence")
        job_set = "+".join(job["name"] for job in manifest.get("jobs", []))
        name = f"{kind}-{job_set}-{short}" if job_set else f"{kind}-{short}"
        target = bundle / name
        if target.exists() or target in targets:
            raise DeclareError(f"{target} already exists")
        targets.append(target)

    for (directory, manifest), target in zip(manifests, targets):
        for name in [*manifest.get("files", {}), "manifest.json"]:
            if not name.startswith("logs/"):
                (target / name).parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(directory / name, target / name)

    rows = roadmap_rows(roadmap)
    jobs = []
    retained = []
    for (directory, manifest), target in zip(manifests, targets):
        names = ", ".join(job["name"] for job in manifest.get("jobs", [])) or ", ".join(
            " ".join(command["argv"]) for command in manifest.get("commands", [])
        )
        digest = hashlib.sha256((target / "manifest.json").read_bytes()).hexdigest()
        jobs.append(f"the {manifest.get('kind', 'evidence')} run ({names}) on {manifest.get('host', FILL)}")
        retained.append(f"`{target.name}/manifest.json` SHA-256 `{digest}`")
    held = "\n".join(f"| {row} | {relink(rows[row][1][5])} | {FILL} |" for row in batch)
    text = f"""# {page.upper()} declaration record, {day}

{who} declared {listed(batch)} held on {day}.{ACCEPTANCE[declarer]} This record binds the
declaration under the release rule in [GOVERNANCE.md](../GOVERNANCE.md), and it is one batched
declaration under [ADR-0148]({ADR}).

| Binding | Value |
| --- | --- |
| Page | `{page}` |
| Source revision | `{revision}` |
| Declared | {day} |
| Required jobs | {'; '.join(jobs) or FILL} |
| Evidence bundle | {'; '.join(retained) or FILL} |
| Compatibility promise | None. The tree is in greenfield incubation under [ADR-0126](../docs/decisions/0126-stability-is-earned-in-stages.md) |
| Artifacts | None released |
| Public wording | {FILL}: the STATUS.md sentence or claims row this changes, or none |

### Rows

| Row | Acceptance | Recorded limitation |
| --- | --- | --- |
{held}

### Limitations

- {FILL}
"""
    write(record, text)
    return record


def apply(root: Path, record: Path, tag: str) -> list[str]:
    if not TAG.match(tag):
        raise DeclareError(f"{tag} is not an annotated evidence tag such as evidence-2027-01")
    text = read(record)
    unfilled = [str(number + 1) for number, line in enumerate(text.split("\n")) if FILL in line]
    if unfilled:
        raise DeclareError(f"{record} still has {FILL} on lines {', '.join(unfilled)}")
    found = re.search(r"\| Source revision \| `([0-9a-f]{40})`", text)
    if not found:
        raise DeclareError(f"{record} names no full source revision")
    revision = resolve_revision(root, found.group(1))
    page = re.search(r"\| Page \| `(m\d+)`", text)
    day = re.search(r"\| Declared \| (\d{4}-\d{2}-\d{2}) \|", text)
    if not page or not day:
        raise DeclareError(f"{record} names no page or date")
    table = text.split("### Rows", 1)[-1].split("\n### ", 1)[0]
    batch = sorted(
        {
            row
            for line in table.split("\n")
            if line.startswith("| ")
            for row in ROW_ID.findall(lanes.cells(line)[0])
        }
    )
    if not batch:
        raise DeclareError(f"{record} declares no rows")
    declarer = declarer_of(text)
    roadmap = read(root / "ROADMAP.md")
    defects = readiness_defects(batch, roadmap) + scope_defects(batch, roadmap, declarer)
    if defects:
        raise DeclareError("\n".join(defects))

    name = f"{page.group(1)}.md"
    page_path = root / DECLARATIONS / name
    short = revision[:7]
    existing = read(page_path) if page_path.exists() else PREAMBLE.format(title=page.group(1).upper())
    if f"{SECTION}{short}`" in existing:
        raise DeclareError(f"{page_path} already declares {short}")
    digest = hashlib.sha256(record.read_bytes()).hexdigest()
    section = f"""
## Held at `{short}`

| Binding | Value |
| --- | --- |
| Source revision | `{revision}` |
| Declared | {day.group(1)} |
| Declarer | {named(declarer, milestone_of(batch, roadmap), "../decisions")} |
| Record | [{record.name}]({BLOB}/{tag}/evidence/{record.name}), SHA-256 `{digest}` |

Rows: {', '.join(batch)}
"""
    lines = roadmap.split("\n")
    for row, (number, fields) in roadmap_rows(roadmap).items():
        if row in batch:
            fields[1] = "held"
            fields[5] = f"Held at `{short}` ([declaration]({DECLARATIONS}/{name}))"
            lines[number] = "| " + " | ".join(fields) + " |"
    write(root / "ROADMAP.md", "\n".join(lines))
    write(page_path, existing.rstrip("\n") + "\n" + section)
    return batch


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    commands = parser.add_subparsers(dest="command", required=True)
    drafting = commands.add_parser("draft", help="write the record into the bundle for the declarer to complete")
    drafting.add_argument("--rows", nargs="+", required=True, help="roadmap row ids, e.g. G-024")
    drafting.add_argument("--revision", default="HEAD", help="the revision the evidence binds")
    drafting.add_argument("--evidence", type=Path, action="append", default=[], help="a manifest directory")
    drafting.add_argument("--page", required=True, help="the milestone's page, e.g. m2")
    drafting.add_argument("--bundle", type=Path, required=True, help="a directory outside the tree for the reports")
    drafting.add_argument("--date", default=Date.today().isoformat())
    drafting.add_argument("--declarer", choices=sorted(ACCEPTANCE), default="owner")
    applying = commands.add_parser("apply", help="hold the rows the completed record declares")
    applying.add_argument("record", type=Path)
    applying.add_argument("--tag", required=True, help="the evidence-* tag whose tree holds the bundle under evidence/")
    args = parser.parse_args(argv)
    try:
        if args.command == "draft":
            record = draft(
                ROOT, args.rows, args.revision, args.evidence, args.date, args.page, args.bundle, args.declarer
            )
            print(f"drafted {record}; replace every {FILL}, then apply it")
        else:
            batch = apply(ROOT, args.record.resolve(), args.tag)
            print(f"held {listed(batch)}. Update STATUS.md if a stated fact moved;")
            print("`python scripts/lanes.py` shows the rows that became ready.")
    except DeclareError as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
