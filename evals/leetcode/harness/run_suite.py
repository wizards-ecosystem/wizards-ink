"""WZAUDIT: record formatter, checker and backend evidence for declared audit cases."""
import argparse
import json
from pathlib import Path
import sys

from evidence import DEFAULT_WZI, SUITE, compiler_identity, markdown, provenance, run, sha256, stamp, successful, tree_identity, write_json

SCHEMA = 2
PASS = {"kind": "tests-pass", "fmt": "canonical"}


def parse_json_array(result):
    def object_fields(pairs):
        values = {}
        for key, value in pairs:
            if key in values:
                raise ValueError(f"duplicate JSON field: {key}")
            values[key] = value
        return values

    def invalid_constant(value):
        raise ValueError(f"non-JSON numeric value: {value}")

    try:
        rows = json.loads(result["stdout"], object_pairs_hook=object_fields, parse_constant=invalid_constant)
    except (json.JSONDecodeError, TypeError) as error:
        raise ValueError(f"expected one JSON array: {error}") from error
    if not isinstance(rows, list) or any(not isinstance(row, dict) for row in rows):
        raise ValueError("expected an array of objects")
    return rows


def parse_tests(result):
    rows = parse_json_array(result)
    for row in rows:
        if not isinstance(row.get("test"), str) or type(row.get("passed")) is not bool:
            raise ValueError("test rows require a name and a boolean passed field")
        if not isinstance(row.get("output"), str) or "report" not in row:
            raise ValueError("test rows require output and report evidence")
        if row["passed"] != (row["report"] is None):
            raise ValueError("passed and report fields disagree")
    return rows


def parse_diagnostics(result):
    rows = parse_json_array(result)
    for row in rows:
        if not isinstance(row.get("code"), str) or row.get("severity") not in ("error", "warning", "note") or not isinstance(row.get("message"), str):
            raise ValueError("malformed diagnostic row")
    return rows


def parsed_step(command, timeout, parser=None):
    result = run(command, timeout)
    if parser is not None:
        try:
            result["parsed"] = parser(result)
        except ValueError as error:
            result["protocol_error"] = str(error)
    return result


def validate_expectation(expectation):
    if not isinstance(expectation, dict) or expectation.get("kind") not in ("tests-pass", "check-rejected", "manual-review"):
        raise ValueError(f"unknown case expectation: {expectation}")
    if expectation["kind"] == "check-rejected":
        codes = expectation.get("codes")
        if not isinstance(codes, list) or not codes or any(not isinstance(code, str) for code in codes):
            raise ValueError("a rejected check requires the expected diagnostic codes")
    if expectation.get("fmt", "canonical") not in ("canonical", "observe"):
        raise ValueError("fmt expectation must be canonical or observe")
    return expectation


def examine(wzi, path, timeout, expectation=None):
    expectation = validate_expectation(dict(expectation or PASS))
    rec = {"file": path.name, "dir": path.parent.name, "source_sha256": sha256(path), "expectation": expectation,
           "steps": {}, "divergence": None, "any_panic": False, "any_timeout": False, "test_count": 0, "tests_failed": []}
    if expectation["kind"] == "manual-review":
        rec["outcome"] = "manual-review"
        return rec
    steps = rec["steps"]
    steps["fmt"] = parsed_step([wzi, "fmt", "--check", path], timeout)
    steps["check"] = parsed_step([wzi, "check", "--deny-warnings", "--format", "json", path], timeout, parse_diagnostics)
    check = steps["check"]
    if successful(check) and any(row["severity"] in ("error", "warning") for row in check.get("parsed", [])):
        check["protocol_error"] = "deny-warnings check succeeded while reporting errors or warnings"
    if expectation["kind"] == "tests-pass" and successful(check) and not check.get("protocol_error"):
        steps["test_vm"] = parsed_step([wzi, "test", "--json", path], timeout, parse_tests)
        steps["test_tw"] = parsed_step([wzi, "test", "--tree-walk", "--json", path], timeout, parse_tests)
        vm, tw = steps["test_vm"], steps["test_tw"]
        if "parsed" in vm and "parsed" in tw:
            rec["divergence"] = vm["parsed"] != tw["parsed"] or vm["exit"] != tw["exit"] or vm["stderr"] != tw["stderr"]
        tests = vm.get("parsed", [])
        rec["test_count"] = len(tests)
        rec["tests_failed"] = [{"index": index, "test": row["test"]} for index, row in enumerate(tests) if not row["passed"]]
    rec["any_panic"] = any(step["panic"] for step in steps.values())
    rec["any_timeout"] = any(step["timeout"] for step in steps.values())
    rec["source_stable"] = rec["source_sha256"] == sha256(path)
    if not rec["source_stable"]:
        outcome = "input-changed"
    elif any(step["error"] for step in steps.values()):
        outcome = "process-error"
    elif rec["any_panic"]:
        outcome = "internal-panic"
    elif rec["any_timeout"]:
        outcome = "timeout"
    elif any(step.get("protocol_error") for step in steps.values()):
        outcome = "protocol-error"
    elif expectation["kind"] == "check-rejected":
        codes = sorted(row["code"] for row in check.get("parsed", []) if row["severity"] == "error")
        outcome = "expected-rejection" if check["exit"] == 1 and codes == sorted(expectation["codes"]) else "unexpected-check-result"
    elif not successful(check):
        outcome = "check-failed"
    elif rec["divergence"]:
        outcome = "backend-divergence"
    elif not rec["test_count"]:
        outcome = "no-tests"
    elif any(not successful(steps[name]) or any(not row["passed"] for row in steps[name].get("parsed", [])) for name in ("test_vm", "test_tw")):
        outcome = "tests-failed"
    else:
        outcome = "pass"
    if outcome in ("pass", "expected-rejection") and expectation.get("fmt", "canonical") == "canonical" and not successful(steps["fmt"]):
        outcome = "fmt-drift"
    rec["outcome"] = outcome
    return rec


def load_expectations(path):
    if path is None:
        return {}
    data = json.loads(Path(path).read_text(encoding="utf-8"))
    cases = data.get("cases")
    if not isinstance(cases, dict):
        raise ValueError("expectations must contain a cases object keyed by suite-relative path")
    return {name: validate_expectation(value) for name, value in cases.items()}


def reusable(record, path, expectation):
    return record.get("outcome") in ("pass", "expected-rejection") and record.get("source_stable") is True and record.get("source_sha256") == sha256(path) and record.get("expectation") == expectation


def summarize(payload):
    lines = ["<!-- WZAUDIT: generated evidence summary. -->", "", f"# Audit run {payload['stamp']}", "",
             f"Compiler binary: `{payload['provenance']['binary']['sha256']}`.",
             f"Source association: {payload['provenance']['source_binding']}. Complete: {payload['complete']}.", "",
             "| Case | Outcome | Test rows | Reused |", "| --- | --- | ---: | --- |"]
    for rec in payload["records"]:
        lines.append(f"| {markdown(rec['dir'] + '/' + rec['file'])} | {rec['outcome']} | {rec['test_count']} | {bool(rec.get('reused_from'))} |")
    return "\n".join(lines) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dir", default="problems", choices=("problems", "probes", "all"))
    parser.add_argument("--filter", default="")
    parser.add_argument("--wzi", default=str(DEFAULT_WZI))
    parser.add_argument("--build", action="store_true")
    parser.add_argument("--timeout", type=float, default=60)
    parser.add_argument("--expectations", type=Path)
    parser.add_argument("--resume", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--quiet", action="store_true")
    parser.add_argument("--no-write", action="store_true")
    args = parser.parse_args(argv)
    if args.timeout <= 0:
        parser.error("--timeout must be positive")
    expectations = load_expectations(args.expectations)
    directories = ("problems", "probes") if args.dir == "all" else (args.dir,)
    files = sorted(path for directory in directories for path in (SUITE / directory).glob("*.wzi") if args.filter in path.name)
    if not files:
        parser.error("selection contains no cases")
    identity = provenance(args.wzi, args.build)
    wzi = identity["binary"]["path"]
    harness = tree_identity(Path(__file__).parent.glob("*.py"))
    prior = None
    if args.resume:
        prior = json.loads(args.resume.read_text(encoding="utf-8"))
        if prior.get("schema") != SCHEMA or prior.get("provenance", {}).get("binary", {}).get("sha256") != identity["binary"]["sha256"] or prior.get("harness", {}).get("sha256") != harness["sha256"] or prior.get("timeout") != args.timeout:
            parser.error("resume requires the same schema, binary, harness and timeout")
        if prior.get("binary_stable") is False or prior.get("compiler_inputs_stable") is False:
            parser.error("cannot resume evidence from a run whose inputs changed")
    previous = {(row["dir"], row["file"]): row for row in (prior or {}).get("records", [])}
    payload = {"tag": "WZAUDIT", "schema": SCHEMA, "stamp": stamp(), "provenance": identity, "harness": harness,
               "timeout": args.timeout, "selection": [path.relative_to(SUITE).as_posix() for path in files], "records": [], "complete": False}
    output = args.output or SUITE / "results" / (payload["stamp"] + ".json")
    if output.exists() or output.with_suffix(".md").exists():
        parser.error("output already exists; choose a new record path")
    for path in files:
        relative = path.relative_to(SUITE).as_posix()
        expectation = expectations.get(relative, PASS if path.parent.name == "problems" else {"kind": "manual-review"})
        old = previous.get((path.parent.name, path.name))
        if old and reusable(old, path, expectation):
            rec = dict(old, reused_from=str(args.resume))
        else:
            rec = examine(wzi, path, args.timeout, expectation)
        payload["records"].append(rec)
        if not args.no_write:
            write_json(output, payload)
        if not args.quiet:
            print(f"{rec['outcome']:>22}  {relative}")
    payload["binary_stable"] = sha256(wzi) == identity["binary"]["sha256"]
    payload["compiler_inputs_stable"] = compiler_identity()["sha256"] == identity["compiler_inputs"]["sha256"]
    payload["complete"] = True
    summary = summarize(payload)
    if not args.no_write:
        write_json(output, payload)
        output.with_suffix(".md").write_text(summary, encoding="utf-8", newline="\n")
    if args.quiet or args.no_write:
        print(summary)
    return 0 if payload["binary_stable"] and payload["compiler_inputs_stable"] and all(row["outcome"] in ("pass", "expected-rejection") for row in payload["records"]) else 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError) as error:
        print(f"audit harness: {error}", file=sys.stderr)
        sys.exit(2)
