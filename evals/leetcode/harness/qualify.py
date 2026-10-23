"""WZAUDIT: project completed family comparison runs into the qualification record.

Each qualified entry binds its problem source, its four drivers, the run that executed
them, and its review. Lines are counted by `source_size`; readability comes from the
independent review that read the bound solver region; allocations and diagnostics come from
the run. A problem is qualified only when its family run completed on every route.
"""

import argparse
from collections import Counter
import json
from pathlib import Path
import subprocess
import sys

import compare_arrays
import source_size
from evidence import REPO, SUITE, compiler_identity, sha256, write_json

SEEDS = {
    4: {"go": ["median"], "rs": ["median"]},
    36: {"go": ["validSudoku"], "rs": ["valid_sudoku"]},
    73: {"py": ["set_zeroes"], "go": ["setZeroes"], "rs": ["set_zeroes"]},
    84: {"go": ["largestRectangle"], "rs": ["largest_rectangle"]},
    146: {"wzi": ["lru_cache", "get", "put"], "py": ["LruCache"], "go": ["LruCache", "newCache"], "rs": ["LruCache"]},
    155: {"wzi": ["min_stack", "push", "pop", "top", "get_min"], "py": ["MinStack"], "go": ["MinStack", "Constructor"], "rs": ["MinStack"]},
    202: {"go": ["happy"], "rs": ["happy"]},
    206: {"py": ["reverse_list"], "go": ["reverseList"], "rs": ["reverse_list"]},
    208: {"wzi": ["new_trie", "insert", "search", "starts_with"], "py": ["Trie"], "go": ["Trie", "Constructor"], "rs": ["Trie"]},
    211: {"wzi": ["word_dictionary", "add_word", "search"], "py": ["WordDictionary"], "go": ["WordDictionary", "Constructor"], "rs": ["WordDictionary"]},
    239: {"go": ["slidingMaximum"], "rs": ["sliding_maximum"]},
    295: {"wzi": ["median_finder", "add_num", "find_median"], "py": ["MedianFinder"], "go": ["MedianFinder", "addNum", "findMedian"], "rs": ["MedianFinder"]},
    297: {"wzi": ["serialize", "deserialize"], "py": ["Codec"], "rs": ["Codec"]},
    704: {"go": ["binarySearch"], "rs": ["binary_search"]},
    973: {"go": ["closest"], "rs": ["closest"]},
}
ROUTES = ("wizzy", "wizzy-tree", "python", "go", "rust")
BASE = "8349ef68"


def at_base(path):
    done = subprocess.run(["git", "show", f"{BASE}:{path}"], cwd=REPO, capture_output=True, check=True)
    return done.stdout.decode("utf-8")


def camel(name):
    head, *rest = name.split("_")
    return head + "".join(part.title() for part in rest)


DATA_TYPES = ("ListNode", "TreeNode", "Node", "Tree")


def seeds(number, solver, language, text, declares_types):
    default = camel(solver) if language == "go" else solver
    if language == "wzi":
        return list(SEEDS.get(number, {}).get(language, [default]))
    chosen = list(SEEDS.get(number, {}).get(language, [default]))
    if declares_types:
        declared = {name for name, _, _ in source_size.declarations(text, language)}
        chosen.extend(name for name in DATA_TYPES if name in declared and name not in chosen)
    return chosen


def load(path):
    return json.loads(Path(path).read_text(encoding="utf-8"))


def binding(path):
    path = Path(path)
    shown = path.resolve().relative_to(REPO.resolve()).as_posix() if path.resolve().is_relative_to(REPO.resolve()) else str(path)
    return {"path": shown, "sha256": sha256(path)}


def compiler_difference(identity, current):
    then = {item["file"]: item["sha256"] for item in identity["files"]}
    return {"compiler_inputs_sha256": identity["sha256"],
            "differs_from_this_tree": sorted(name for name in set(then) | set(current) if then.get(name) != current.get(name))}


def maximum(rows, key):
    best = max(rows, key=lambda row: row[key])
    return {"value": best[key], "case": best["case"]}


def allocations(entry):
    summary = {}
    for item in entry["allocations"]:
        rows = item["metrics"]
        language = item["language"]
        if language == "python":
            summary[language] = {"peak_tracked_bytes": maximum(rows, "peak_tracked_bytes")}
        elif language == "go":
            summary[language] = {"total_alloc_bytes": maximum(rows, "total_alloc_bytes"), "mallocs": maximum(rows, "mallocs")}
        elif language == "rust":
            summary[language] = {"requested_bytes": maximum(rows, "requested_bytes"), "allocations": maximum(rows, "allocations")}
        else:
            summary[language] = {row["phase"]: {key: row["counters"][key] for key in
                                                ("allocations", "cow_clones", "retains", "peak_live", "live")}
                                 for row in rows}
    summary["boundary"] = ("Largest per-case value over the whole population, case index into the family's "
                           "ordered population. Python traced bytes, Go runtime counters and Rust allocator "
                           "events are different populations; the Wizzy rows cover the whole guest wrapper.")
    return summary


def diagnostics(entry):
    routes = []
    for item in entry["correctness"]:
        stderr = Path(item["process"]["stderr_artifact"]["path"])
        routes.append({"route": item["language"], "exit": item["process"]["exit"],
                       "stderr_bytes": stderr.stat().st_size, "stderr_sha256": item["process"]["stderr_artifact"]["sha256"]})
    return routes


def pin(entry, family, number):
    oracle = compare_arrays.family_oracle(family)
    rows = [row for row in oracle.cases(load(compare_arrays.family_directory(family) / "cases.json")) if row["problem"] == number]
    index = next((i for i, row in enumerate(rows) if row.get("native_diagnostic")),
                 next(i for i, row in enumerate(rows) if row["domain"] == "original"))
    wizzy = next(item for item in entry["correctness"] if item["language"] == "wizzy")
    output = Path(wizzy["process"]["stdout_artifact"]["path"]).read_text(encoding="utf-8").splitlines()[index]
    return {"case": rows[index]["name"], "input": compare_arrays.encode_cases([rows[index]]).rstrip("\n"), "output": output}


LANGUAGE_NAMES = {"wzi": "wzi", "wizzy": "wzi", "py": "py", "python": "py", "go": "go", "rs": "rs", "rust": "rs"}
SIZE_KEYS = ("solver_source_lines", "solver_helper_lines", "solver_helpers_and_domain_types_lines")


def old_readability(previous, number):
    entry = next((row for row in previous["selectedEntries"] if row["id"] == number), None)
    if entry is None:
        return None
    judged = {}
    for item in entry["sizeReadabilityFourConcreteSources"]:
        language = LANGUAGE_NAMES[item["language"].lower()]
        nested = item.get("readability", {})
        score = nested.get("score", item.get("readabilityScore", item.get("readability_score")))
        rationale = (nested.get("localityControlNaming") or item.get("readabilityRationale")
                     or item.get("readability_reasoning"))
        if type(score) is not int or not rationale:
            raise ValueError(f"LC{number}: previous {language} judgment incomplete")
        recorded = next(item["size"][key] for key in SIZE_KEYS if key in item["size"])
        judged[language] = {"score": score, "locality": rationale,
                            "context": nested.get("requiredContext", ""),
                            "source": "previous qualification judgment of the unchanged solver region",
                            "previous_size": {"solver_source_lines": recorded}}
    return judged


def build(runs, previous_path, reviews_path, authoring_path, catalogue_path):
    previous = load(previous_path)
    reviews = {row["id"]: row for row in load(reviews_path)["reviews"]}
    authoring = load(authoring_path)
    catalog = {row["id"]: row for row in load(SUITE / "problems" / "catalog.json")["problems"]}
    manifest = load(SUITE / "problems" / "manifest.json")
    entries, rescored, run_bindings = [], [], []
    current = {item["file"]: item["sha256"] for item in compiler_identity()["files"]}
    for family, path in runs:
        receipt = load(path)
        if receipt.get("family") != family or receipt.get("complete") is not True:
            raise ValueError(f"{family}: run receipt incomplete")
        wzi = load(receipt["wzi_receipt"]["path"])
        run_bindings.append(dict(binding(path), family=family, build_receipt=receipt["build_receipt"],
                                 wzi_receipt=receipt["wzi_receipt"], wzi_binary_sha256=wzi["binary"]["sha256"],
                                 compiler=compiler_difference(wzi["compiler_inputs"], current)))
        contract = compare_arrays.load_contract(family=family)
        records = {row["problem"]: row for row in receipt["records"]}
        for row in contract["problems"]:
            number = row["id"]
            entry = records[number]
            if entry["outcome"] != "pass-original-and-explicit-extensions":
                raise ValueError(f"LC{number}: run outcome {entry['outcome']}")
            folder = compare_arrays.family_directory(family) / row["directory"]
            regions = [("fn", row["solver"]), *[("fn", helper["name"]) for helper in row.get("helpers", [])],
                       *[(item["kind"], item["name"]) for item in row.get("declarations", [])]]
            size, drivers = {}, {}
            for language in ("wzi", "py", "go", "rs"):
                driver = folder / f"main.{language}"
                drivers[language] = binding(driver)
                text = driver.read_text(encoding="utf-8")
                size[language] = source_size.measure(
                    text, language, seeds(number, row["solver"], language, text, bool(row.get("declarations"))))
            review = reviews.get(number)
            history = old_readability(previous, number)
            readability = {}
            if review and "wzi" in review.get("readability", {}):
                readability = {language: dict(review["readability"][language], source="review-batch14-2026-10-22")
                               for language in ("wzi", "py", "go", "rs")}
            elif history:
                readability = dict(history)
                if review and "wzi_after" in review.get("readability", {}):
                    readability["wzi"] = dict(review["readability"]["wzi_after"], source="review-batch14-2026-10-22")
                    rescored.append({"id": number, "readability_before": review["readability"]["wzi_before"]["score"],
                                     "readability_after": review["readability"]["wzi_after"]["score"],
                                     "wizzy_solver_lines_recorded_before": history["wzi"]["previous_size"]["solver_source_lines"],
                                     "wizzy_solver_lines_before": source_size.measure(
                                         at_base(row["source"]), "wzi", seeds(number, row["solver"], "wzi", "", False))["solver_source_lines"],
                                     "wizzy_solver_lines_after": size["wzi"]["solver_source_lines"],
                                     "base": BASE,
                                     "equivalence": review.get("equivalence")})
            if set(readability) != {"wzi", "py", "go", "rs"}:
                raise ValueError(f"LC{number}: no readability judgment for every language")
            correctness = {item["language"]: item["assessment"] for item in entry["correctness"]}
            if set(correctness) != set(ROUTES) or any(item["error"] for item in entry["correctness"]):
                raise ValueError(f"LC{number}: incomplete correctness routes")
            friction = [item for item in authoring["friction"] if item["problem"] == number]
            previous_entry = next((item for item in previous["selectedEntries"] if item["id"] == number), None)
            entries.append({
                "id": number, "title": catalog[number]["title"], "category": catalog[number]["category"],
                "family": family, "statement": row["statement"],
                "originalDomain": row.get("original_domain") or previous_entry["originalDomain"],
                "cost": {"time": row.get("source_time") or previous_entry["sourceComplexityAndOwnership"]["cost"]["time"],
                         "storage": (row.get("source_auxiliary_storage")
                                     or previous_entry["sourceComplexityAndOwnership"]["cost"]["storage"]),
                         "class": "argued from source; finite outputs and allocations below are tested"},
                "source": {"path": row["source"], "sha256": row["source_sha256"], "solver": row["solver"],
                           "regions": [{"kind": kind, "name": name} for kind, name in regions]},
                "drivers": drivers,
                "size": size,
                "readability": readability,
                "correctness": {"cases": correctness["wizzy"]["rows"], "original": correctness["wizzy"]["original"],
                                "output_integers": correctness["wizzy"]["output_integer_count"],
                                "routes": list(ROUTES), "relation": "complete outputs checked by the family oracle on every route"},
                "processSeconds": {language: value["median"] for language, value in entry["process_seconds"].items()},
                "allocations": allocations(entry),
                "diagnostics": {"routes": diagnostics(entry),
                                "authoringFriction": friction or (previous_entry or {}).get("friction") or [],
                                "frictionSource": ("author-batch14-2026-10-22" if friction else
                                                   "previous qualification" if previous_entry and previous_entry.get("friction") else "none reported")},
                "review": {"verdict": review["verdict"] if review else "accepted in the previous qualification",
                           "record": "review-batch14-2026-10-22" if review else "previous qualification reviews"},
                "pin": pin(entry, family, number),
                "previouslyQualified": previous_entry is not None,
            })
    entries.sort(key=lambda item: item["id"])
    qualified = {item["id"]: item for item in entries}
    catalogue = load(catalogue_path)
    measured = {record["file"]: record["outcome"] for record in catalogue["records"]}
    uncovered = {item["problem"]: item for item in authoring["uncoveredObligations"]}
    dispositions = []
    previous_ids = {row["id"] for row in previous["selectedEntries"]}
    for row in manifest["problems"]:
        number = row["id"]
        definition = catalog[number]
        item = {"id": number, "category": definition["category"], "file": row["file"], "present": row["present"],
                "currentVerification": measured.get(row["file"], "absent" if not row["present"] else "not-run"),
                "qualified": number in qualified, "previouslyQualified": number in previous_ids}
        if number in qualified:
            item["family"] = qualified[number]["family"]
        elif definition["wizzy_scope"] == "out":
            item["reason"] = "Out of scope by the catalogue's reviewed prediction: " + definition["scope_reason"]
        elif number in PREMIUM:
            item["reason"] = ("The primary statement is premium-only and unverified, so no original contract can be "
                              "bound" + (" (the local codec program also times out under WZA-011)" if number == 271 else ""))
        else:
            item["reason"] = "Not authored in this refresh"
        if number in uncovered:
            item["uncoveredObligation"] = uncovered[number]["obligation"] + ": " + uncovered[number]["reason"]
        dispositions.append(item)
    by_category = {}
    for item in dispositions:
        counts = by_category.setdefault(item["category"], Counter())
        counts["catalog"] += 1
        counts["present"] += item["present"]
        counts["qualifiedBefore"] += item["previouslyQualified"]
        counts["qualifiedAfter"] += item["qualified"]
    verification = Counter(item["currentVerification"] for item in dispositions)
    return {
        "tag": "WZAUDIT", "schema": 2,
        "kind": "Cross-family algorithm comparison qualification; nonnormative",
        "status": ("Comparison evidence for the qualified solutions at the bound sources and run receipts. "
                   "No roadmap row is declared held by this record."),
        "date": "2026-10-22",
        "governingClauses": previous["governingClauses"],
        "catalogueCompiler": compiler_difference(catalogue["provenance"]["compiler_inputs"], current),
        "inputs": {"previousQualification": binding(previous_path), "independentReview": binding(reviews_path),
                   "authorInspection": binding(SUITE / "results" / "review-batch13-2026-10-22.json"),
                   "authoring": binding(authoring_path), "catalogueRun": binding(catalogue_path),
                   "manifest": binding(SUITE / "problems" / "manifest.json"), "comparisonRuns": run_bindings},
        "counts": {"catalog": len(dispositions), "qualified": len(entries),
                   "previouslyQualified": len(previous_ids), "present": sum(item["present"] for item in dispositions),
                   "families": dict(Counter(item["family"] for item in entries)),
                   "byCategory": {name: dict(value) for name, value in sorted(by_category.items())},
                   "currentVerification": dict(verification)},
        "all150Dispositions": dispositions,
        "rescored": rescored,
        "selectedEntries": entries,
        "interpretation": [
            "Finite original-domain cases with complete outputs checked by an independent oracle are tested evidence, not a universal proof.",
            "Source complexity and ownership are argued; allocation rows are tested at the bound binaries and populations.",
            "Readability scores are independent source judgments, not a human reader study.",
            "Process seconds are contended development observations, not a ranking.",
            "currentVerification is the full-catalogue run: formatting, warning-free checking and every test block on both backends at a 120-second process budget.",
            "Each run names the compiler inputs it was built from and any file in which they differ from the tree this record was built in; an integration-test file is not part of the wzi binary.",
        ],
    }


PREMIUM = {252, 253, 261, 269, 271, 286, 323}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--run", action="append", default=[], help="FAMILY=PATH of a completed comparison receipt")
    parser.add_argument("--previous", type=Path, required=True)
    parser.add_argument("--reviews", type=Path, default=SUITE / "results" / "review-batch14-2026-10-22.json")
    parser.add_argument("--authoring", type=Path, default=SUITE / "results" / "author-batch14-2026-10-22.json")
    parser.add_argument("--catalogue", type=Path, required=True)
    parser.add_argument("--output", type=Path, default=SUITE / "qualification.json")
    args = parser.parse_args(argv)
    runs = [tuple(item.split("=", 1)) for item in args.run]
    if {family for family, _ in runs} != set(compare_arrays.FAMILIES):
        parser.error("every comparison family needs exactly one completed run")
    record = build(runs, args.previous, args.reviews, args.authoring, args.catalogue)
    write_json(args.output, record)
    print(f"qualified {record['counts']['qualified']} of {record['counts']['catalog']}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, KeyError, StopIteration) as error:
        print(f"qualification: {error}", file=sys.stderr)
        sys.exit(1)
