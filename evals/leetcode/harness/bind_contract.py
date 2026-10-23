"""WZAUDIT: recompute a family contract's source bindings from the current problem files.

Every hash, region and historical manifest row is derived again; nothing is copied from the
previous contract except the reviewed contract text. A `--review` record is added to the
prior reviews of each problem whose current source it reviews. The changes are printed so a
rebinding is recorded beside the commit that makes it.
"""

import argparse
import hashlib
import json
from pathlib import Path
import sys

import compare_arrays
from evidence import REPO, SUITE, sha256, write_json


def digest(text):
    return hashlib.sha256(text.encode()).hexdigest()


def reviewed(path, number, source_sha256):
    rows = json.loads(Path(path).read_text(encoding="utf-8")).get("reviews", [])
    return any(row.get("id") == number and row.get("source_sha256") == source_sha256 for row in rows)


def bind(family, reviews):
    path = compare_arrays.family_directory(family) / "contract.json"
    contract = json.loads(path.read_text(encoding="utf-8"))
    archive = compare_arrays.historical_manifest(contract)
    regions = family in compare_arrays.REGION_FAMILIES
    changes = []
    for row in contract["problems"]:
        source = SUITE / "problems" / (row["directory"] + ".wzi")
        text = source.read_bytes().decode("utf-8")
        fresh = {"source": source.relative_to(REPO).as_posix(), "source_sha256": sha256(source),
                 "solver_sha256": digest(compare_arrays.named_solver(text, row["solver"]))}
        if regions:
            fresh["solver_region_sha256"] = digest(compare_arrays.named_region(text, "fn", row["solver"]))
        if "helpers" in row:
            fresh["helpers"] = [dict({"name": helper["name"],
                                      "sha256": digest(compare_arrays.named_solver(text, helper["name"]))},
                                     **({"region_sha256": digest(compare_arrays.named_region(text, "fn", helper["name"]))}
                                        if regions else {}))
                                for helper in row["helpers"]]
        if "declarations" in row:
            fresh["declarations"] = [{"kind": item["kind"], "name": item["name"],
                                      "sha256": digest(compare_arrays.named_region(text, item["kind"], item["name"]))}
                                     for item in row["declarations"]]
        if "original_manifest_row" in row:
            fresh["original_manifest_row"] = next(item for item in archive["problems"] if item["id"] == row["id"])
        prior = list(row.get("prior_reviews") or [])
        for review in reviews:
            entry = {"path": (SUITE / "results" / Path(review).name).relative_to(REPO).as_posix(), "sha256": sha256(review)}
            if reviewed(review, row["id"], fresh["source_sha256"]):
                prior = [item for item in prior if item["path"] != entry["path"]] + [entry]
        fresh["prior_reviews"] = prior
        for key, value in fresh.items():
            if row.get(key) != value:
                changes.append((row["id"], key, "rebound" if key in row and row[key] else "bound"))
                row[key] = value
    write_json(path, contract)
    return changes


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("family", choices=tuple(compare_arrays.FAMILIES))
    parser.add_argument("--review", action="append", type=Path, default=[])
    args = parser.parse_args(argv)
    for review in args.review:
        if review.resolve().parent != (SUITE / "results").resolve():
            parser.error("a bound review lives in evals/leetcode/results")
    for number, key, kind in bind(args.family, args.review):
        print(f"LC{number}: {kind} {key}")
    compare_arrays.load_contract(family=args.family)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, KeyError, StopIteration) as error:
        print(f"contract binding: {error}", file=sys.stderr)
        sys.exit(1)
