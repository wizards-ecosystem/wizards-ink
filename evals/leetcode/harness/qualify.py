"""WZAUDIT: project completed family comparison runs into the qualification record.

Each qualified entry binds its problem source, its four drivers, the run that executed
them, and its review. Lines are counted by `source_size`; readability comes from the
independent review that read the bound solver region; allocations and diagnostics come from
the run. A problem is qualified only when its family run completed on every route.
"""

import argparse
from collections import Counter
import datetime as dt
import json
from pathlib import Path
import statistics
import sys

import compare_arrays
import run_suite
import source_size
from evidence import REPO, SUITE, compiler_identity, sha256, successful, write_json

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
ROUTES = ("wizzy", "python", "go", "rust")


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


def load(path, inputs=None):
    if inputs is not None:
        inputs.add(Path(path).resolve())
    return json.loads(Path(path).read_text(encoding="utf-8"))


def binding(path):
    path = Path(path)
    shown = path.resolve().relative_to(REPO.resolve()).as_posix() if path.resolve().is_relative_to(REPO.resolve()) else str(path)
    return {"path": shown, "sha256": sha256(path)}


def compiler_difference(identity, current):
    then = {item["file"]: item["sha256"] for item in identity["files"]}
    return {"compiler_inputs_sha256": identity["sha256"],
            "differs_from_this_tree": sorted(name for name in set(then) | set(current) if then.get(name) != current.get(name))}


def retained(reference, inputs=None):
    path = Path(reference["path"])
    if not path.is_absolute():
        path = REPO / path
    if not path.is_file() or sha256(path) != reference.get("sha256"):
        raise ValueError(f"missing or changed retained artifact: {path}")
    if inputs is not None:
        inputs.add(path.resolve())
    return path


def process_output(process, required=True, inputs=None):
    output = {stream: retained(process[stream + "_artifact"], inputs).read_text(encoding="utf-8")
              for stream in ("stdout", "stderr")}
    if required and not successful(process):
        raise ValueError("retained process did not succeed")
    return output


def unique(rows, key, label):
    result = {row[key]: row for row in rows}
    if len(result) != len(rows):
        raise ValueError(f"duplicate {label}")
    return result


def execution_inputs(family):
    directory = compare_arrays.family_directory(family)
    files = [directory / "cases.json", SUITE / "problems" / "catalog.json"]
    files.extend(SUITE / "harness" / name for name in
                 ("compare_arrays.py", "comparison_inputs.py", compare_arrays.FAMILIES[family][0] + ".py",
                  "evidence.py", "rust_allocation.rs"))
    files.extend(compare_arrays.ARRAYS / "observer" / name for name in
                 ("Cargo.toml", "Cargo.lock", "src/main.rs"))
    return {path.relative_to(REPO).as_posix(): sha256(path) for path in files}


def comparison(family, path, contract, inputs=None):
    receipt = load(path, inputs)
    if receipt.get("tag") != "WZAUDIT" or receipt.get("schema") != compare_arrays.RUN_SCHEMA:
        raise ValueError(f"{family}: run receipt schema {receipt.get('schema')} is not {compare_arrays.RUN_SCHEMA}; "
                         "an older run also checked the tree walker, so measure the family again")
    flags = ("complete", "source_stable", "tools_stable", "compiler_inputs_stable",
             "binaries_stable", "materialized_inputs_stable")
    if receipt.get("family") != family or any(receipt.get(key) is not True for key in flags):
        raise ValueError(f"{family}: run receipt incomplete or unstable")
    drivers = compare_arrays.check_drivers(contract, family)
    if receipt.get("source_bindings") != drivers:
        raise ValueError(f"{family}: comparison driver bindings changed")
    execution = execution_inputs(family)
    if inputs is not None:
        inputs.update((REPO / name).resolve() for name in drivers.keys() | execution.keys())
    if any(receipt.get("input_bindings", {}).get(name) != digest for name, digest in execution.items()):
        raise ValueError(f"{family}: comparison oracle or population inputs changed")
    builds = load(retained(receipt["build_receipt"], inputs))
    wzi = load(retained(receipt["wzi_receipt"], inputs))
    if (builds.get("complete") is not True or builds.get("family") != family
            or builds.get("source_bindings") != drivers
            or builds.get("compiler_inputs") != wzi.get("compiler_inputs")
            or wzi.get("source_binding") != "built-from-recorded-inputs" or not successful(wzi["build"])):
        raise ValueError(f"{family}: comparison build provenance does not match")
    if any(builds.get("input_bindings", {}).get(name) != digest for name, digest in execution.items()):
        raise ValueError(f"{family}: comparison build inputs changed")
    records = unique(receipt["records"], "problem", "comparison problem")
    if set(records) != {row["id"] for row in contract["problems"]}:
        raise ValueError(f"{family}: incomplete comparison population")
    selected = compare_arrays.family_oracle(family).cases(load(compare_arrays.family_directory(family) / "cases.json"))
    for row in contract["problems"]:
        number = row["id"]
        entry = records[number]
        if "original_domain" in row and (entry.get("original_domain") != row["original_domain"]
                or entry.get("source_cost") != {"time": row["source_time"], "auxiliary_storage": row["source_auxiliary_storage"]}):
            raise ValueError(f"LC{number}: comparison contract claims changed")
        chosen = [row for row in selected if row["problem"] == number]
        comparison_entry(entry, chosen, receipt, family, inputs)
    return receipt, wzi, records


def comparison_entry(entry, chosen, receipt, family, inputs=None):
    number = entry["problem"]
    if entry.get("outcome") != "pass-original-and-explicit-extensions":
        raise ValueError(f"LC{number}: comparison did not pass")
    if retained(entry["input"], inputs).read_bytes() != compare_arrays.encode_cases(chosen).encode("utf-8"):
        raise ValueError(f"LC{number}: comparison input population changed")
    correctness = unique(entry["correctness"], "language", "correctness route")
    if set(correctness) != set(ROUTES):
        raise ValueError(f"LC{number}: incomplete correctness routes")
    for item in correctness.values():
        output = process_output(item["process"], inputs=inputs)
        assessment = compare_arrays.assess(chosen, output["stdout"], family)
        if item.get("error") is not None or item.get("assessment") != assessment:
            raise ValueError(f"LC{number}: correctness assessment disagrees with retained output")
    runs, warmups = receipt["runs"], receipt["warmups"]
    if type(runs) is not int or runs < 2 or type(warmups) is not int or warmups < 0:
        raise ValueError("invalid comparison sample schedule")
    expected = {(language, index) for language in ("wizzy", "python", "go", "rust")
                for index in range(runs + warmups)}
    samples = {(item["language"], item["iteration"]): item for item in entry["samples"]}
    if len(samples) != len(entry["samples"]) or set(samples) != expected:
        raise ValueError(f"LC{number}: incomplete comparison samples")
    for (language, index), item in samples.items():
        output = process_output(item["process"], inputs=inputs)
        if (item.get("error") is not None or item.get("warmup") is not (index < warmups)
                or item.get("assessment") != compare_arrays.assess(chosen, output["stdout"], family)):
            raise ValueError(f"LC{number}: sample assessment disagrees with retained output")
    for language in ("wizzy", "python", "go", "rust"):
        seconds = [samples[language, index]["process"]["seconds"] for index in range(warmups, warmups + runs)]
        if entry["process_seconds"][language] != {"samples": seconds, "median": statistics.median(seconds)}:
            raise ValueError(f"LC{number}: timing summary disagrees with samples")
    observers = unique(entry["allocations"], "language", "allocation observer")
    required = {"python", "go", "rust", "wizzy-vm"} | ({"wizzy-native"} if family == "arrays" else set())
    if set(observers) != required:
        raise ValueError(f"LC{number}: incomplete allocation observers")
    for language, item in observers.items():
        output = process_output(item["process"], inputs=inputs)
        if language.startswith("wizzy-"):
            metrics = compare_arrays.wizzy_allocation_rows(output["stdout"], chosen, language.removeprefix("wizzy-"), family)
        else:
            compare_arrays.assess(chosen, output["stdout"], family)
            metrics = compare_arrays.allocation_rows(language, output["stderr"], len(chosen))
        if item.get("error") is not None or item.get("metrics") != metrics:
            raise ValueError(f"LC{number}: allocation summary disagrees with retained output")
    if family != "arrays":
        native = entry["native_diagnostic"]
        diagnostic = [row for row in chosen if row["native_diagnostic"]]
        if retained(native["input"], inputs).read_bytes() != compare_arrays.encode_cases(diagnostic).encode("utf-8"):
            raise ValueError(f"LC{number}: native diagnostic population changed")
        output = process_output(native["process"], required=native.get("outcome") == "complete", inputs=inputs)
        if native.get("outcome") == "complete":
            metrics = compare_arrays.wizzy_allocation_rows(output["stdout"], diagnostic, "native", family)
            if native.get("error") is not None or native.get("metrics") != metrics:
                raise ValueError(f"LC{number}: native summary disagrees with retained output")
        elif native.get("outcome") != "refused" or not native.get("error") or native.get("metrics") is not None:
            raise ValueError(f"LC{number}: invalid native diagnostic disposition")


def catalogue_result(path, current, inputs=None):
    record = load(path, inputs)
    if (record.get("tag") != "WZAUDIT" or record.get("schema") != run_suite.SCHEMA
            or record.get("complete") is not True or record.get("binary_stable") is not True
            or record.get("compiler_inputs_stable") is not True or record.get("timeout") != 120):
        raise ValueError("catalogue needs a complete stable 120-second run in the current receipt schema")
    provenance = record["provenance"]
    if (provenance.get("source_binding") != "built-from-recorded-inputs" or not successful(provenance["build"])
            or compiler_difference(provenance["compiler_inputs"], current)["differs_from_this_tree"]):
        raise ValueError("catalogue compiler is not the current source-bound candidate")
    harness = {item["file"]: item["sha256"] for item in record["harness"]["files"]}
    for name in ("run_suite.py", "evidence.py"):
        source = SUITE / "harness" / name
        if inputs is not None:
            inputs.add(source.resolve())
        if harness.get(source.relative_to(REPO).as_posix()) != sha256(source):
            raise ValueError("catalogue runner inputs changed")
    expected = {"problems/" + path.name: path for path in (SUITE / "problems").glob("*.wzi")}
    if inputs is not None:
        inputs.update(path.resolve() for path in expected.values())
    rows = unique(record["records"], "file", "catalogue file")
    if (len(record["selection"]) != len(expected) or set(record["selection"]) != set(expected)
            or {row["dir"] + "/" + row["file"] for row in rows.values()} != set(expected)):
        raise ValueError("catalogue selection is not the complete current corpus")
    for row in rows.values():
        source = expected[row["dir"] + "/" + row["file"]]
        if row.get("source_stable") is not True or row.get("source_sha256") != sha256(source):
            raise ValueError("catalogue source binding changed")
        if row.get("expectation") != run_suite.PASS:
            raise ValueError("catalogue has a different source acceptance")
        if row.get("outcome") == "pass":
            steps = row["steps"]
            if (any(not successful(steps[key]) or steps[key].get("protocol_error")
                    for key in ("fmt", "check", "test_vm"))
                    or any(item["severity"] in ("error", "warning") for item in run_suite.parse_diagnostics(steps["check"]))):
                raise ValueError("catalogue pass disagrees with retained check outcomes")
            tests = run_suite.parse_tests(steps["test_vm"])
            if not tests or not all(item["passed"] for item in tests):
                raise ValueError("catalogue pass disagrees with retained tests")
    return record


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
        stderr = retained(item["process"]["stderr_artifact"])
        routes.append({"route": item["language"], "exit": item["process"]["exit"],
                       "stderr_bytes": stderr.stat().st_size, "stderr_sha256": item["process"]["stderr_artifact"]["sha256"]})
    return routes


def pin(entry, family, number):
    oracle = compare_arrays.family_oracle(family)
    rows = [row for row in oracle.cases(load(compare_arrays.family_directory(family) / "cases.json")) if row["problem"] == number]
    index = next((i for i, row in enumerate(rows) if row.get("native_diagnostic")),
                 next(i for i, row in enumerate(rows) if row["domain"] == "original"))
    wizzy = next(item for item in entry["correctness"] if item["language"] == "wizzy")
    output = retained(wizzy["process"]["stdout_artifact"]).read_text(encoding="utf-8").splitlines()[index]
    return {"case": rows[index]["name"], "input": compare_arrays.encode_cases([rows[index]]).rstrip("\n"), "output": output}


LANGUAGE_NAMES = {"wzi": "wzi", "wizzy": "wzi", "py": "py", "python": "py", "go": "go", "rs": "rs", "rust": "rs"}
SIZE_KEYS = ("solver_source_lines", "solver_helper_lines", "solver_helpers_and_domain_types_lines")


def old_readability(previous, number, drivers):
    entry = next((row for row in previous["selectedEntries"] if row["id"] == number), None)
    if entry is None:
        return None
    judged = {}
    if previous.get("schema") in (2, 3):
        for language, judgment in entry["readability"].items():
            if entry["drivers"].get(language) == drivers.get(language):
                judged[language] = dict(judgment, previous_size=entry["size"][language])
        return judged
    for item in entry["sizeReadabilityFourConcreteSources"]:
        language = LANGUAGE_NAMES[item["language"].lower()]
        if {key: item[key] for key in ("path", "sha256")} != drivers.get(language):
            continue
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


def reviewed_readability(row, drivers, previous, review, previous_path, reviews_path):
    number = row["id"]
    history = old_readability(previous, number, drivers) or {}
    judged = {language: dict(value, source="previous qualification of the unchanged driver",
                            record=binding(previous_path)) for language, value in history.items()}
    if review is not None:
        if (review.get("source_sha256") != row["source_sha256"]
                or review.get("file") != Path(row["source"]).relative_to(SUITE.relative_to(REPO)).as_posix()
                or review.get("drivers") != drivers or review.get("verdict") != "accept"):
            raise ValueError(f"LC{number}: review is not bound to the current four sources")
        for language, value in review.get("readability", {}).items():
            if language == "wzi_after":
                language = "wzi"
            if language in ("wzi", "py", "go", "rs"):
                judged[language] = dict(value, source=Path(reviews_path).name, record=binding(reviews_path))
    if set(judged) != {"wzi", "py", "go", "rs"}:
        raise ValueError(f"LC{number}: no source-bound readability judgment for every language")
    for language, value in judged.items():
        if type(value.get("score")) is not int or not 1 <= value["score"] <= 5 or not value.get("locality"):
            raise ValueError(f"LC{number}: incomplete {language} readability judgment")
    return judged


def build(runs, previous_path, reviews_path, authoring_path, catalogue_path, inputs=None):
    if inputs is None:
        inputs = set()
    previous = load(previous_path, inputs)
    if previous.get("schema") not in (1, 2, 3):
        raise ValueError("unsupported previous qualification schema")
    previous_entries = unique(previous["selectedEntries"], "id", "previous qualification problem")
    reviews = unique(load(reviews_path, inputs)["reviews"], "id", "review problem")
    authoring = load(authoring_path, inputs)
    catalog = {row["id"]: row for row in load(SUITE / "problems" / "catalog.json", inputs)["problems"]}
    manifest = load(SUITE / "problems" / "manifest.json", inputs)
    entries, rescored, run_bindings = [], [], []
    current = {item["file"]: item["sha256"] for item in compiler_identity()["files"]}
    inputs.update((REPO / name).resolve() for name in current)
    catalogue = catalogue_result(catalogue_path, current, inputs)
    families = [family for family, _ in runs]
    if len(families) != len(set(families)) or set(families) != set(compare_arrays.FAMILIES):
        raise ValueError("every comparison family needs exactly one completed run")
    for family, path in runs:
        contract = compare_arrays.load_contract(family=family)
        inputs.add((compare_arrays.family_directory(family) / "contract.json").resolve())
        inputs.add((SUITE / "results" / ("manifest-baseline-" + contract["original_manifest_sha256"] + ".json")).resolve())
        inputs.update((REPO / review["path"]).resolve()
                      for row in contract["problems"] for review in row["prior_reviews"])
        receipt, wzi, records = comparison(family, path, contract, inputs)
        run_bindings.append(dict(binding(path), family=family, build_receipt=receipt["build_receipt"],
                                 wzi_receipt=receipt["wzi_receipt"], wzi_binary_sha256=wzi["binary"]["sha256"],
                                 measured_at=receipt["stamp"],
                                 compiler=compiler_difference(wzi["compiler_inputs"], current)))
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
            readability = reviewed_readability(row, drivers, previous, review, previous_path, reviews_path)
            correctness = {item["language"]: item["assessment"] for item in entry["correctness"]}
            if set(correctness) != set(ROUTES) or any(item["error"] for item in entry["correctness"]):
                raise ValueError(f"LC{number}: incomplete correctness routes")
            friction = [item for item in authoring["friction"] if item["problem"] == number]
            previous_entry = previous_entries.get(number)
            prior_cost = (previous_entry or {}).get("cost") or (previous_entry or {}).get("sourceComplexityAndOwnership", {}).get("cost", {})
            prior_diagnostics = (previous_entry or {}).get("diagnostics", {})
            prior_friction = prior_diagnostics.get("authoringFriction") or (previous_entry or {}).get("friction") or []
            entries.append({
                "id": number, "title": catalog[number]["title"], "category": catalog[number]["category"],
                "family": family, "statement": row["statement"],
                "originalDomain": row.get("original_domain") or previous_entry["originalDomain"],
                "cost": {"time": row.get("source_time") or prior_cost["time"],
                         "storage": (row.get("source_auxiliary_storage")
                                     or prior_cost["storage"]),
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
                                "authoringFriction": friction or prior_friction,
                                "frictionSource": (Path(authoring_path).name if friction else
                                                   "previous qualification" if prior_friction else "none reported")},
                "review": {"verdict": review["verdict"] if review else "accepted in the previous qualification",
                           "record": binding(reviews_path) if review else binding(previous_path)},
                "pin": pin(entry, family, number),
                "previouslyQualified": previous_entry is not None,
            })
    entries.sort(key=lambda item: item["id"])
    qualified = {item["id"]: item for item in entries}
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
                              "bound")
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
        "tag": "WZAUDIT", "schema": 3,
        "kind": "Cross-family algorithm comparison qualification; nonnormative",
        "status": ("Comparison evidence for the qualified solutions at the bound sources and run receipts. "
                   "No roadmap row is declared held by this record."),
        "date": dt.date.fromisoformat(catalogue["stamp"][:10]).isoformat(),
        "governingClauses": previous["governingClauses"],
        "catalogueCompiler": compiler_difference(catalogue["provenance"]["compiler_inputs"], current),
        "inputs": {"previousQualification": binding(previous_path), "independentReview": binding(reviews_path),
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
            "currentVerification records each full-catalogue outcome at 120 seconds; only pass establishes formatting, warning-free checking and every test block on the VM.",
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
    inputs = {path.resolve() for path in
              (args.previous, args.reviews, args.authoring, args.catalogue, *(Path(path) for _, path in runs))}
    record = build(runs, args.previous, args.reviews, args.authoring, args.catalogue, inputs)
    output = args.output.resolve()
    if output in inputs or (output.exists() and any(output.samefile(path) for path in inputs)):
        parser.error("output must not overwrite an evidence input")
    write_json(args.output, record)
    print(f"qualified {record['counts']['qualified']} of {record['counts']['catalog']}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, KeyError, StopIteration) as error:
        print(f"qualification: {error}", file=sys.stderr)
        sys.exit(1)
