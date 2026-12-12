"""Run the Wizzy, Python, Go and Rust solutions of each suite problem and compare size and time."""

import argparse
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import time
from pathlib import Path

SUITE = Path(__file__).resolve().parent
REPO = SUITE.parent.parent
BUILD = SUITE / "results" / "build"
LANGUAGES = {"wzi": "Wizzy", "wzi-native": "Wizzy native", "py": "Python", "go": "Go", "rs": "Rust"}
DEFAULT_LANGUAGES = ["wzi", "py", "go", "rs"]
COMMENT = {"wzi": "//", "py": "#", "go": "//", "rs": "//"}
DECLARATION = {
    "wzi": r"(?:pub\s+)?(?:fn|struct|enum)\s+(\w+)",
    "go": r"func\s+\((?:\w+\s+)?\*?(\w+)\)\s*(\w+)|func\s+(\w+)|type\s+(\w+)|(?:var|const)\s+(\w+)",
    "rs": r"(?:pub\s+)?(?:fn|struct|enum|const|static|type)\s+(\w+)|impl(?:<[^>]*>)?\s+(?:\w+(?:<[^>]*>)?\s+for\s+)?(\w+)",
}
ATTRIBUTE = {"py": "@", "rs": "#["}
WORD = re.compile(r"[A-Za-z_]\w*")


def declarations(lines, language):
    """(name, owner, body lines) per top-level declaration; methods carry their type as owner."""
    found, pending, index = [], [], 0
    while index < len(lines):
        line, end = lines[index], index + 1
        if line.startswith(ATTRIBUTE.get(language, "@@")):
            pending.append(line)
            index = end
            continue
        name = owner = None
        if language == "py":
            match = re.match(r"(?:def|class)\s+(\w+)|([A-Z_][A-Z0-9_]*)\s*=", line)
            if match:
                name = match[1] or match[2]
                while end < len(lines) and (not lines[end].strip() or lines[end][0] in " \t#"):
                    end += 1
        else:
            match = re.match(DECLARATION[language], line)
            if match and language == "go":
                owner, name = match[1], match[2] or match[3] or match[4] or match[5]
            elif match and language == "rs":
                owner, name = match[2], match[1] or f"impl {match[2]}"
            elif match:
                name = match[1]
            if match:
                end = index
                while lines[end].rstrip().endswith(("{", "(")):
                    end += 1
                    while end < len(lines) and not lines[end].startswith(("}", ")")):
                        end += 1
                end += 1
        if match:
            found.append((name, owner, pending + lines[index:end]))
        pending, index = [], end
    return found


def solver_lines(text, language, seeds):
    items = declarations(text.splitlines(), language)
    names = {name for name, _, _ in items}
    missing = [seed for seed in seeds if seed not in names]
    if missing:
        sys.exit(f"{language}: solver declarations not found: {missing}")
    chosen, pending = set(), list(seeds)
    while pending:
        current = pending.pop()
        if current in chosen:
            continue
        chosen.add(current)
        for name, owner, body in items:
            if name == current or owner == current:
                pending.extend(word for word in WORD.findall("\n".join(body)) if word in names)
                pending.extend(other for other, other_owner, _ in items if other_owner == current)
    lines = [line for name, owner, body in items if name in chosen or owner in chosen for line in body]
    return sum(1 for line in lines if line.strip() and not line.strip().startswith(COMMENT[language]))


def camel(name):
    head, *rest = name.split("_")
    return head + "".join(part.title() for part in rest)


def timed(command):
    started = time.perf_counter()
    done = subprocess.run(command, cwd=REPO, capture_output=True, text=True)
    return done, (time.perf_counter() - started) * 1000


def build(language, source, name, directory):
    binary = directory / f"{name}-{language}"
    if language == "go":
        command, env = ["go", "build", "-trimpath", "-o", binary, source], {"GO111MODULE": "off", "GOWORK": "off"}
    else:
        crate = "lc_" + re.sub(r"\W", "_", name)
        command, env = ["rustc", "--edition=2024", "-O", "--crate-name", crate, source, "-o", binary], {}
    done = subprocess.run(command, capture_output=True, text=True, env={**os.environ, **env})
    if done.returncode:
        sys.exit(f"{name} {language}: build failed\n{done.stderr}")
    return binary


def build_wizzy(source, name, wzi, directory):
    """Build once; compilation is recorded separately from process execution."""
    suffix = ".exe" if os.name == "nt" else ""
    binary = directory / f"{name}-wzi-native{suffix}"
    binary.unlink(missing_ok=True)
    command = [wzi, "build", "--offline", "--emit", "exe", "--output", binary, source]
    done, milliseconds = timed(command)
    return binary, done, milliseconds


def rows(text):
    """Only the order of complete rows may vary. Keep each row's order and multiplicity."""
    tokens = text.split()
    if len(tokens) < 2 or tokens[0] != "R":
        raise ValueError("missing row header")
    found, at = [], 2
    while at < len(tokens):
        width = int(tokens[at])
        at += 1
        if str(width) != tokens[at - 1] or not 0 <= width <= len(tokens) - at:
            raise ValueError("invalid row length")
        found.append(tokens[at : at + width])
        at += width
    if tokens[1] != str(len(found)):
        raise ValueError("wrong row count")
    return sorted(found)


def matches(entry, text):
    if not entry.get("unordered"):
        return text.strip() == entry["output"].strip()
    try:
        return rows(text) == rows(entry["output"])
    except ValueError:
        return False


def run_language(entry, language, args, wzi, input_path):
    name, directory = entry["name"], SUITE / "comparisons" / entry["family"] / entry["name"]
    source_language = "wzi" if language == "wzi-native" else language
    source = directory / f"main.{source_language}"
    default = camel(entry["solver"]) if language == "go" else entry["solver"]
    seeds = entry.get("seeds", {}).get(source_language, [default])
    lines = solver_lines(source.read_text(encoding="utf-8"), source_language, seeds)
    details = {}
    if language == "wzi-native":
        binary, built, build_ms = build_wizzy(source, name, wzi, input_path.parent)
        details = {"mode": "standalone", "compiler": str(wzi), "build_ms": build_ms, "runs": args.runs}
        if built.returncode or not binary.is_file():
            error = (built.stderr or built.stdout).strip()[:300] or "build produced no executable"
            return {"lines": lines, "ms": None, "error": error, **details}
        command = [binary, input_path]
    elif language == "wzi":
        command = [wzi, "run", source, "--", input_path]
    elif language == "py":
        command = [sys.executable, source, input_path]
    else:
        command = [build(language, source, name, input_path.parent), input_path]
    times = []
    for _ in range(args.runs):
        done, milliseconds = timed(command)
        if done.returncode or not matches(entry, done.stdout):
            return {"lines": lines, "ms": None, "error": (done.stderr or done.stdout).strip()[:300] or "no output", **details}
        times.append(milliseconds)
    return {"lines": lines, "ms": statistics.median(times), **details}


def table(rows, languages):
    header = ["problem"] + [f"{LANGUAGES[language]} {unit}" for language in languages for unit in ("lines", "ms")]
    body = []
    totals = {language: [0, 0.0, False] for language in languages}
    for entry, results in rows:
        cells = [f"{entry['id']} {entry['title']}"[:44]]
        for language in languages:
            result = results[language]
            totals[language][0] += result["lines"]
            totals[language][1] += result["ms"] or 0
            totals[language][2] |= result["ms"] is None
            cells += [str(result["lines"]), "FAIL" if result["ms"] is None else f"{result['ms']:.1f}"]
        body.append(cells)
    body.append(["total"] + [cell for language in languages for cell in (
        str(totals[language][0]), "FAIL" if totals[language][2] else f"{totals[language][1]:.1f}"
    )])
    widths = [max(len(row[i]) for row in [header, *body]) for i in range(len(header))]
    return "\n".join(
        "  ".join(cell.ljust(widths[i]) if i == 0 else cell.rjust(widths[i]) for i, cell in enumerate(row))
        for row in [header, *body]
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--wzi", default="wzi", help="the wzi executable (default: wzi on PATH)")
    parser.add_argument("--filter", default="", help="only problems whose id or name contains this text")
    parser.add_argument("--languages", nargs="+", choices=LANGUAGES, default=DEFAULT_LANGUAGES)
    parser.add_argument("--runs", type=int, default=5, help="timed runs per solution; the median is reported")
    parser.add_argument("--output", type=Path, default=SUITE / "results" / "compare.json", help="JSON result path")
    parser.add_argument("--build-dir", type=Path, default=BUILD, help="directory for build outputs and input")
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be at least 1")
    tools = {"wzi": args.wzi, "wzi-native": args.wzi, "py": sys.executable, "go": "go", "rs": "rustc"}
    missing = [f"{tools[language]} ({LANGUAGES[language]})" for language in args.languages if not shutil.which(tools[language])]
    if missing:
        sys.exit("missing tool: " + ", ".join(missing))
    wzi = shutil.which(args.wzi)
    if wzi is not None:
        wzi = str(Path(wzi).resolve())
    entries = [e for e in json.loads((SUITE / "suite.json").read_text(encoding="utf-8")) if args.filter in f"{e['id']} {e['name']}"]
    if not entries:
        sys.exit("no problem matches the filter")
    directory = args.build_dir.resolve()
    directory.mkdir(parents=True, exist_ok=True)
    input_path = directory / "input.txt"
    rows, failures = [], []
    for entry in entries:
        input_path.write_text(entry["input"] + "\n", encoding="utf-8", newline="\n")
        results = {language: run_language(entry, language, args, wzi, input_path) for language in args.languages}
        rows.append((entry, results))
        failures += [f"{entry['name']} {language}: {r['error']}" for language, r in results.items() if r["ms"] is None]
    print(table(rows, args.languages))
    record = [{"id": e["id"], "name": e["name"], "results": r} for e, r in rows]
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(record, indent=1) + "\n", encoding="utf-8", newline="\n")
    if failures:
        sys.exit("comparison failed:\n" + "\n".join(failures))


if __name__ == "__main__":
    main()
