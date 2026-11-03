"""WZAUDIT: reconcile portable recovered authoring records, catalog, files and measured runs."""
import argparse
from collections import Counter, defaultdict
import json
import math
from pathlib import Path
import re
import sys

from evidence import REPO, SUITE, compiler_identity, markdown, sha256, write_json

FILE_RE = re.compile(r"lc(\d{4})_[a-z0-9_]+\.wzi\Z")
REVIEW_RE = re.compile(r"review(?:-batch[1-9]\d*)?-\d{4}-\d{2}-\d{2}\.json\Z")
SCOPE_RE = re.compile(r"scope-review-\d{4}-\d{2}-\d{2}\.json\Z")
HASH_RE = re.compile(r"[0-9a-f]{64}\Z")


def valid_hash(value):
    return isinstance(value, str) and HASH_RE.fullmatch(value) is not None


def within(root, relative):
    if not isinstance(relative, str) or Path(relative).is_absolute():
        raise ValueError("evidence paths must be relative")
    path = (Path(root) / relative).resolve()
    path.relative_to(Path(root).resolve())
    return path


def reviewed_file(record):
    file = record.get("file", "")
    match = FILE_RE.fullmatch(file.removeprefix("problems/")) if isinstance(file, str) and file.startswith("problems/") else None
    if not match or not valid_hash(record.get("source_sha256")):
        raise ValueError("implementation reviews require a canonical problem path and source hash")
    number = int(match[1])
    if "id" in record and (type(record["id"]) is not int or record["id"] != number):
        raise ValueError("implementation review id disagrees with its filename")
    return number


def load_reviews(results, catalog_path):
    catalog = json.loads(Path(catalog_path).read_text(encoding="utf-8"))["problems"]
    definitions = {row["id"]: row for row in catalog}
    artifacts, observations = [], []
    for path in sorted(Path(results).glob("*.json")):
        kind = "implementation" if REVIEW_RE.fullmatch(path.name) else "scope" if SCOPE_RE.fullmatch(path.name) else None
        if kind is None:
            continue
        payload = json.loads(path.read_text(encoding="utf-8"))
        if not isinstance(payload, dict):
            raise ValueError(f"review must be an object: {path}")
        rows = payload.get("reviews" if kind == "implementation" else "records")
        if payload.get("tag") != "WZAUDIT" or type(payload.get("schema")) is not int or payload["schema"] != 1 or not isinstance(rows, list) or not isinstance(payload.get("reviewer"), str):
            raise ValueError(f"invalid portable {kind} review: {path}")
        relative = path.resolve().relative_to(SUITE.resolve()).as_posix()
        digest = sha256(path)
        artifact = {"path": relative, "sha256": digest, "kind": kind,
                    "record": {key: value for key, value in payload.items() if key not in ("reviews", "records")}}
        if kind == "scope":
            recorded_catalog = payload.get("catalog", {})
            if recorded_catalog.get("path") != "problems/catalog.json" or not valid_hash(recorded_catalog.get("sha256")):
                raise ValueError("scope review requires its recorded catalog identity")
            artifact["catalog_matches"] = recorded_catalog["sha256"] == sha256(catalog_path)
            laws = payload.get("law_sources")
            if not isinstance(laws, list) or not laws:
                raise ValueError("scope review requires recorded law/context sources")
            artifact["law_sources"] = []
            for law in laws:
                if not isinstance(law, dict) or not valid_hash(law.get("sha256")):
                    raise ValueError("scope law/context source requires a recorded hash")
                source = within(REPO, law.get("path"))
                current = sha256(source) if source.is_file() else None
                artifact["law_sources"].append({"path": law["path"], "recorded_sha256": law["sha256"], "current_sha256": current, "matches": current == law["sha256"]})
            artifact["context_matches"] = all(law["matches"] for law in artifact["law_sources"])
        seen = set()
        for record in rows:
            if not isinstance(record, dict):
                raise ValueError("review rows must be objects")
            number = reviewed_file(record) if kind == "implementation" else record.get("id")
            if type(number) is not int or number not in definitions or number in seen:
                raise ValueError("review problem identities must be unique catalog ids")
            seen.add(number)
            observation = {"review": relative, "review_sha256": digest, "kind": kind, "problem_id": number, "record": record}
            if kind == "scope":
                definition = definitions[number]
                if type(record.get("denominator_weight")) is not int or record["denominator_weight"] != 1 or not isinstance(record.get("reviewed_scope"), dict) or not isinstance(record.get("implementation"), dict):
                    raise ValueError("scope rows must retain unit denominator weight and separate scope/implementation records")
                implementation = record["implementation"]
                if implementation.get("status") == "missing":
                    if "path" in implementation or "sha256" in implementation:
                        raise ValueError("a missing implementation cannot carry a reviewed source identity")
                elif implementation.get("status") == "present-not-credited-by-scope-review":
                    reviewed_file({"file": implementation.get("path"), "source_sha256": implementation.get("sha256"), "id": number})
                else:
                    raise ValueError("scope implementation state must be explicit")
                if not isinstance(record.get("primary_source"), dict) or record["primary_source"].get("id") != number:
                    raise ValueError("scope primary-source identity disagrees with its task")
                original = {key: definition.get(key) for key in ("wizzy_scope", "scope_reason", "needs")}
                identity_matches = all(record.get(key) == definition.get(key) for key in ("id", "slug", "title", "category")) and record.get("original_prediction") == original
                observation.update(catalog_matches=artifact["catalog_matches"], catalog_row_matches=identity_matches, context_matches=artifact["context_matches"])
            observations.append(observation)
        if kind == "scope" and (seen != set(definitions) or payload["catalog"].get("denominator") != len(definitions)):
            raise ValueError("scope review must retain every catalog identity and the complete denominator")
        artifacts.append(artifact)
    return artifacts, observations


def entry_reviews(number, file, present_sha, observations, kind):
    matched = []
    for row in observations:
        if row["problem_id"] != number or row["kind"] != kind:
            continue
        record = row["record"]
        if kind == "implementation":
            current = bool(present_sha and record["source_sha256"] == present_sha and record["file"] == "problems/" + file)
            matched.append(dict(row, current_source=current))
        else:
            implementation = record["implementation"]
            implementation_matches = (implementation.get("sha256") == present_sha and implementation.get("path") == "problems/" + file) if present_sha else implementation.get("status") == "missing"
            current = row["catalog_matches"] and row["catalog_row_matches"] and row["context_matches"] and implementation_matches
            matched.append(dict(row, implementation_snapshot_matches=implementation_matches, current_inputs=current))
    key = "current_source" if kind == "implementation" else "current_inputs"
    status = ("current-source-reviewed" if kind == "implementation" else "current-inputs-reviewed") if any(row[key] for row in matched) else "review-inputs-changed" if matched else "not-reviewed"
    return {"status": status, "evidence": "static review only; no executable verification or pass credit", "observations": matched}


def load_recovery(path):
    payload = json.loads(Path(path).read_text(encoding="utf-8"))
    rows = payload.get("authoring")
    if payload.get("tag") != "WZAUDIT" or not isinstance(rows, list):
        raise ValueError("expected a portable WZAUDIT recovery record with authoring rows")
    for row in rows:
        if not isinstance(row, dict) or row.get("stage") not in ("author", "verify", "repair", "judge") or not FILE_RE.fullmatch(row.get("file", "")) or not isinstance(row.get("result"), dict):
            raise ValueError("invalid recovered authoring row")
    return payload


def build_entries(rows, catalog, problem_dir, existing=(), observations=(), compiler_sha=None, reviews=()):
    history = defaultdict(list)
    for row in rows:
        history[row["file"]].append(row)
    legacy = {entry["file"]: entry for entry in existing}
    files = {}
    for path in sorted(Path(problem_dir).glob("*.wzi")):
        match = FILE_RE.fullmatch(path.name)
        if not match:
            raise ValueError(f"noncanonical problem filename: {path.name}")
        number = int(match[1])
        if number in files:
            raise ValueError(f"duplicate problem id {number}: {files[number].name}, {path.name}")
        files[number] = path
    definitions = {row["id"]: row for row in catalog}
    if len(definitions) != len(catalog):
        raise ValueError("catalog contains duplicate problem ids")
    for number, path in files.items():
        definitions.setdefault(number, {"id": number, "slug": path.stem[7:], "scope": "unclassified"})
    for file in history:
        number = int(FILE_RE.fullmatch(file)[1])
        definitions.setdefault(number, {"id": number, "slug": file[7:-4], "scope": "unclassified"})
    entries = []
    for number, definition in sorted(definitions.items()):
        path = files.get(number)
        candidates = [name for name in history if int(FILE_RE.fullmatch(name)[1]) == number]
        file = path.name if path else candidates[0] if candidates else f"lc{number:04}_{definition['slug'].replace('-', '_')}.wzi"
        reports = [row for name in candidates for row in history[name]]
        author = next((row["result"] for row in reversed(reports) if row["stage"] in ("author", "repair")), {})
        present_sha = sha256(path) if path else None
        measured = [row for row in observations if row["record"].get("dir") == "problems" and row["record"].get("file") == file]
        current = [row for row in measured if row["record"].get("source_sha256") == present_sha and present_sha and row["record"].get("source_stable") is True and row["current_compiler"]]
        verification = {"status": current[-1]["record"]["outcome"] if current else "not-run",
                        "timeout_seconds": current[-1]["timeout_seconds"] if current else None,
                        "observations": measured}
        entry = {"file": file, "id": number, "catalog": definition, "present": path is not None, "source_sha256": present_sha,
                 "authoring": {"reported_status": author.get("status", "unreported"), "evidence": "historical agent reports; not current verification", "records": reports},
                 "implementation_review": entry_reviews(number, file, present_sha, reviews, "implementation"),
                 "scope_review": entry_reviews(number, file, present_sha, reviews, "scope"),
                 "verification": verification}
        if file in legacy:
            old = legacy[file]
            preserved = old if "authoring" not in old else old.get("legacy_manifest")
            if preserved is not None:
                entry["legacy_manifest"] = preserved
        entries.append(entry)
    return entries


def load_observations(paths, compiler_sha):
    observations = []
    for path in paths:
        payload = json.loads(Path(path).read_text(encoding="utf-8"))
        if payload.get("tag") != "WZAUDIT" or payload.get("schema") not in (2, 3) or any(payload.get(key) is not True for key in ("complete", "binary_stable", "compiler_inputs_stable")):
            raise ValueError(f"run is historical, incomplete or has changed inputs: {path}")
        timeout = payload.get("timeout")
        if type(timeout) not in (int, float) or not math.isfinite(timeout) or timeout <= 0:
            raise ValueError(f"run requires a positive finite process budget: {path}")
        provenance = payload.get("provenance", {})
        current = provenance.get("source_binding") == "built-from-recorded-inputs" and provenance.get("compiler_inputs", {}).get("sha256") == compiler_sha
        relative = Path(path).resolve().relative_to(SUITE.resolve()).as_posix()
        for record in payload.get("records", []):
            observations.append({"run": relative, "run_sha256": sha256(path), "binary_sha256": provenance.get("binary", {}).get("sha256"),
                                 "compiler_inputs_sha256": provenance.get("compiler_inputs", {}).get("sha256"), "source_binding": provenance.get("source_binding"),
                                 "current_compiler": current, "artifact_status": "matching", "timeout_seconds": timeout,
                                 "record": {key: record.get(key) for key in ("dir", "file", "source_sha256", "source_stable", "outcome", "test_count")}})
    return observations


def refresh_observations(observations, compiler_sha):
    refreshed, cache = [], {}
    for row in observations:
        identity = (row["run"], row["run_sha256"])
        if identity not in cache:
            try:
                path = within(SUITE, row["run"])
                status = "missing" if not path.is_file() else "changed" if sha256(path) != row["run_sha256"] else "matching"
                actual = load_observations([path], compiler_sha) if status == "matching" else []
                cache[identity] = (status, {(entry["record"]["dir"], entry["record"]["file"]): entry for entry in actual})
            except (OSError, ValueError, KeyError, TypeError):
                cache[identity] = ("invalid", {})
        status, actual = cache[identity]
        key = (row["record"]["dir"], row["record"]["file"])
        if status == "matching" and key in actual:
            refreshed.append(actual[key])
        else:
            refreshed.append(dict(row, current_compiler=False, artifact_status="record-missing" if status == "matching" else status))
    return refreshed


def summarize(entries, artifacts=()):
    present = sum(entry["present"] for entry in entries)
    reports = sum(len(entry["authoring"]["records"]) for entry in entries)
    counts = Counter(entry["verification"]["status"] for entry in entries)
    budgets = Counter((entry["verification"]["status"], entry["verification"]["timeout_seconds"])
                      for entry in entries if entry["verification"]["timeout_seconds"] is not None)
    reviewed = Counter(entry["implementation_review"]["status"] for entry in entries)
    scopes = Counter(entry["scope_review"]["status"] for entry in entries)
    catalog_matches = sum(any(row["catalog_matches"] and row["catalog_row_matches"] for row in entry["scope_review"]["observations"]) for entry in entries)
    changed_context = sorted({law["path"] for artifact in artifacts if artifact["kind"] == "scope" for law in artifact["law_sources"] if not law["matches"]})
    lines = ["<!-- WZAUDIT: generated reconciliation summary. -->", "", "# Audit inventory and evidence", "",
             f"Catalog: {len(entries)} problems. Files present: {present}. Recovered stage returns: {reports}.",
             "Historical author claims, independent implementation reviews, task-scope reviews and executable verification are separate evidence.",
             "Implementation review: " + ", ".join(f"{key}: {value}" for key, value in sorted(reviewed.items())) + ".",
             "Scope review: " + ", ".join(f"{key}: {value}" for key, value in sorted(scopes.items())) + f". Catalog identity joins matching: {catalog_matches}/{len(entries)}.",
             "Review freshness compares recorded hashes with current files. Scope freshness also includes the catalog and cited law/context; its implementation snapshot never credits a solution or a run.",
             "Changed recorded scope context: " + (", ".join(f"`{path}`" for path in changed_context) if changed_context else "none") + ".",
             "Current verification: " + ", ".join(f"{key}: {value}" for key, value in sorted(counts.items())) + ".",
             "Recorded process budgets: " + (", ".join(f"{status} at {timeout:g}s: {count}" for (status, timeout), count in sorted(budgets.items())) if budgets else "none") + ".",
             "Each budget applies to one subprocess, not the whole file. A pass at a longer budget does not establish a pass at a shorter one; earlier observations remain retained.", "",
             "| Problem | File present | Historical author status | Implementation review | Recorded scope assessment | Scope freshness | Current verification | Process budget (s) |", "| --- | --- | --- | --- | --- | --- | --- | --- |"]
    for entry in entries:
        scopes = entry["scope_review"]["observations"]
        scope = scopes[-1]["record"]["reviewed_scope"].get("disposition", "unreported") if scopes else "unreviewed"
        timeout = entry["verification"]["timeout_seconds"]
        budget = f"{timeout:g}" if timeout is not None else "—"
        lines.append(f"| {markdown(entry['file'])} | {entry['present']} | {markdown(entry['authoring']['reported_status'])} | {entry['implementation_review']['status']} | {markdown(scope)} | {entry['scope_review']['status']} | {entry['verification']['status']} | {budget} |")
    return "\n".join(lines) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--recovery", type=Path, default=SUITE / "results" / "recovery-2026-09-05.json")
    parser.add_argument("--catalog", type=Path, default=SUITE / "problems" / "catalog.json")
    parser.add_argument("--run", action="append", type=Path, default=[])
    parser.add_argument("--reviews", type=Path, default=SUITE / "results")
    parser.add_argument("--output", type=Path, default=SUITE / "problems" / "manifest.json")
    parser.add_argument("--summary", type=Path, default=SUITE / "results" / "reconciliation.md")
    args = parser.parse_args(argv)
    recovery = load_recovery(args.recovery)
    catalog = json.loads(args.catalog.read_text(encoding="utf-8"))["problems"]
    existing = json.loads(args.output.read_text(encoding="utf-8")) if args.output.exists() else {}
    if existing and existing.get("schemaVersion") != 2:
        archive = SUITE / "results" / ("manifest-legacy-" + sha256(args.output)[:16] + ".json")
        if not archive.exists():
            archive.write_bytes(args.output.read_bytes())
    compiler = compiler_identity()["sha256"]
    artifacts, reviews = load_reviews(args.reviews, args.catalog)
    observations = load_observations(args.run, compiler)
    old_observations = [row for entry in existing.get("problems", []) for row in entry.get("verification", {}).get("observations", [])]
    old_observations = refresh_observations(old_observations, compiler)
    unique = {(row["run_sha256"], row["record"]["dir"], row["record"]["file"]): row for row in old_observations + observations}
    entries = build_entries(recovery["authoring"], catalog, SUITE / "problems", existing.get("problems", []), unique.values(), compiler, reviews)
    payload = {"tag": "WZAUDIT", "schemaVersion": 2, "recovery_sha256": sha256(args.recovery), "catalog_sha256": sha256(args.catalog),
               "compiler_inputs_sha256": compiler, "review_artifacts": artifacts, "problems": entries}
    write_json(args.output, payload)
    args.summary.parent.mkdir(parents=True, exist_ok=True)
    args.summary.write_text(summarize(entries, artifacts), encoding="utf-8", newline="\n")
    print(f"reconciled {len(entries)} catalog problems; {sum(entry['present'] for entry in entries)} files present")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, KeyError) as error:
        print(f"manifest reconciliation: {error}", file=sys.stderr)
        sys.exit(2)
