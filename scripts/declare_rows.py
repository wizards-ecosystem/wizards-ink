"""Draft and apply one declaration that holds several roadmap rows (ADR-0148).

`draft` checks that every named row is open and that every edge it depends on, hold
edges included (ADR-0149), is held or in the batch, that the revision is on this branch, and that each evidence manifest passed at that revision
with every digest intact. It copies the evidence reports (not the logs) into
`docs/research/artifacts/` and writes a record whose judgment cells read FILL.

`apply` refuses while any FILL remains, then sets each row `held` in ROADMAP.md with a
link to the record, and lists the record in the research index as a declaration. It
changes nothing unless every check passes. Only the owner, or the release delegate ADR-0167
names for M1, declares; this writes what the declarer decided.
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
RESEARCH = "docs/research"
INDEX = "docs/research/README.md"
ADR = "../decisions/0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md"
FILL = "FILL"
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
    """Rewrite a roadmap cell's links so they resolve from docs/research/."""

    def fix(match: re.Match) -> str:
        target = match.group(1)
        if target.startswith(("http://", "https://", "mailto:")):
            return match.group(0)
        if target.startswith("#"):
            return f"](../../ROADMAP.md{target})"
        return f"](../../{target})"

    return LINK.sub(fix, text)


def listed(rows: list[str]) -> str:
    return rows[0] if len(rows) == 1 else f"{', '.join(rows[:-1])} and {rows[-1]}"


DECLARERS = {
    "owner": "The owner",
    "release-delegate": (
        "The release delegate named under "
        "[ADR-0167](../decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md)"
    ),
}
POSSESSIVE = {"owner": "The owner's", "release-delegate": "The release delegate's"}
ACCEPTANCE = {
    "owner": "",
    "release-delegate": " The delegate accepts responsibility for it, and the owner may reopen it.",
}
SCOPE = {"release-delegate": "M1"}


def scope_defects(batch: list[str], roadmap: str, declarer: str) -> list[str]:
    milestone = SCOPE.get(declarer)
    if milestone is None:
        return []
    within = milestone_rows(roadmap, milestone)
    return [
        f"{row} is not an {milestone} row, and the {declarer} declares only {milestone} rows"
        for row in batch
        if row not in within
    ]


def declarer_of(text: str) -> str:
    for declarer, who in DECLARERS.items():
        if f"{who} declared " in text:
            return declarer
    raise DeclareError("the record names no declarer")


def draft(
    root: Path,
    batch: list[str],
    reference: str,
    evidence: list[Path],
    day: str,
    declarer: str = "owner",
) -> Path:
    who = DECLARERS[declarer]
    batch = sorted(set(batch))
    roadmap = read(root / "ROADMAP.md")
    defects = readiness_defects(batch, roadmap) + scope_defects(batch, roadmap, declarer)
    if defects:
        raise DeclareError("\n".join(defects))
    revision = resolve_revision(root, reference)
    short = revision[:7]
    manifests = [(directory, verified_manifest(directory, revision)) for directory in evidence]
    record = root / RESEARCH / f"milestone-declarations-{day}.md"
    if record.exists():
        raise DeclareError(f"{record} already exists")
    targets = []
    for _, manifest in manifests:
        kind = manifest.get("kind", "evidence")
        job_set = "+".join(job["name"] for job in manifest.get("jobs", []))
        name = f"{kind}-{job_set}-{short}" if job_set else f"{kind}-{short}"
        target = root / RESEARCH / "artifacts" / name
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
    gate = []
    for (directory, manifest), target in zip(manifests, targets):
        names = ", ".join(job["name"] for job in manifest.get("jobs", [])) or ", ".join(
            " ".join(command["argv"]) for command in manifest.get("commands", [])
        )
        link = f"[{target.name}](artifacts/{target.name}/manifest.json)"
        jobs.append(f"the {manifest.get('kind', 'evidence')} run ({names}) on {manifest.get('host', FILL)}, {link}")
        gate.append(
            f"- The {manifest.get('kind', 'evidence')} run at `{short}` passed. Its logs stay with "
            f"the run's evidence directory `{directory.name}`, and their digests are in the "
            "retained manifest."
        )
    held = "\n".join(
        f"| {row} | {relink(rows[row][1][5])} | {FILL} |" for row in batch
    )
    text = f"""# Milestone and gate declarations, {day}

{who} declared {listed(batch)} held on {day}.{ACCEPTANCE[declarer]} This record is the evidence behind that
declaration under the release rule in [GOVERNANCE.md](../../GOVERNANCE.md): it binds one
source revision to the jobs the rows require, the retained evidence, the known limitations,
the compatibility promise, the artifacts, and the public wording. It is evidence, not law.
It is one batched declaration under [ADR-0148]({ADR}).

## What the declaration binds

| Binding | Value |
| --- | --- |
| Source revision | `{revision}` |
| Required jobs | {'; '.join(jobs) or FILL} |
| Compatibility promise | None. The tree is in greenfield incubation under [ADR-0126](../decisions/0126-stability-is-earned-in-stages.md). |
| Artifacts | None released. The retained reports are bound by SHA-256 digests to the revision in their manifests. |
| Public wording | {FILL}: the STATUS.md sentence or claims row this changes, or none |

## Declared held

| Row | Acceptance | Evidence at `{short}` |
| --- | --- | --- |
{held}
| {', '.join(batch)} | {who} declares it held | This record |

## Limitations

- {FILL}

## Synchronization

- ROADMAP.md: {listed(batch)} {'is' if len(batch) == 1 else 'are'} `held`, and each Acceptance cell links this record.
- The [research index](README.md) lists this record as a declaration.
- STATUS.md: {FILL}, or unchanged.

## The gate

{chr(10).join(gate) or '- ' + FILL}
"""
    write(record, text)
    return record


def apply(root: Path, record: Path) -> list[str]:
    text = read(record)
    unfilled = [str(number + 1) for number, line in enumerate(text.split("\n")) if FILL in line]
    if unfilled:
        raise DeclareError(f"{record} still has {FILL} on lines {', '.join(unfilled)}")
    found = re.search(r"\| Source revision \| `([0-9a-f]{40})`", text)
    if not found:
        raise DeclareError(f"{record} names no full source revision")
    revision = resolve_revision(root, found.group(1))
    section = text.split("## Declared held", 1)[-1].split("\n## ", 1)[0]
    batch = sorted(
        {
            row
            for line in section.split("\n")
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

    name = record.name
    lines = roadmap.split("\n")
    for row, (number, fields) in roadmap_rows(roadmap).items():
        if row in batch:
            fields[1] = "held"
            fields[5] = f"{fields[5]} Held at `{revision[:7]}` ([declaration](docs/research/{name}))."
            lines[number] = "| " + " | ".join(fields) + " |"
    index_path = root / INDEX
    index = read(index_path).split("\n")
    at = next((i for i, line in enumerate(index) if " | declaration | " in line), None)
    if at is None:
        raise DeclareError(f"{INDEX} has no declaration row to insert beside")
    index.insert(
        at,
        f"| [{name}]({name}) | declaration | {POSSESSIVE[declarer]} declaration of {listed(batch)} | "
        f"{listed(batch)} {'is' if len(batch) == 1 else 'are'} held at `{revision[:7]}`; "
        "the record states the evidence and limitations |",
    )
    write(root / "ROADMAP.md", "\n".join(lines))
    write(index_path, "\n".join(index))
    return batch


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    commands = parser.add_subparsers(dest="command", required=True)
    drafting = commands.add_parser("draft", help="write the record for the declarer to complete")
    drafting.add_argument("--rows", nargs="+", required=True, help="roadmap row ids, e.g. G-024")
    drafting.add_argument("--revision", default="HEAD", help="the revision the evidence binds")
    drafting.add_argument("--evidence", type=Path, action="append", default=[], help="a manifest directory")
    drafting.add_argument("--date", default=Date.today().isoformat())
    drafting.add_argument("--declarer", choices=sorted(DECLARERS), default="owner")
    applying = commands.add_parser("apply", help="hold the rows the completed record declares")
    applying.add_argument("record", type=Path)
    args = parser.parse_args(argv)
    try:
        if args.command == "draft":
            record = draft(
                ROOT, args.rows, args.revision, args.evidence, args.date, args.declarer
            )
            print(f"drafted {record.relative_to(ROOT).as_posix()}; replace every {FILL}, then apply it")
        else:
            batch = apply(ROOT, args.record.resolve())
            print(f"held {listed(batch)}. Update STATUS.md if a stated fact moved;")
            print("`python scripts/lanes.py` shows the rows that became ready.")
    except DeclareError as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
