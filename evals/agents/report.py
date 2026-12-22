#!/usr/bin/env python3

import argparse
import json
from pathlib import Path

from languages import LANGUAGES, named


def green_in_all(sessions: dict[str, list[dict]]) -> list[int]:
    count = len(next(iter(sessions.values())))
    return [index for index in range(count) if all(rows[index]["repairTurns"] is not None for rows in sessions.values())]


def standing(values: dict[str, int], higher_is_better: bool) -> str:
    others = {language: value for language, value in values.items() if language != "wizzy"}
    best = (max if higher_is_better else min)(others.values())
    names = ", ".join(LANGUAGES[language]["name"] for language, value in others.items() if value == best)
    if values["wizzy"] == best:
        return f"level with {names}"
    word = "ahead of" if (values["wizzy"] > best) == higher_is_better else "behind"
    return f"{word} {names} by {abs(values['wizzy'] - best)}"


def table(host: str, model: str, records: list[dict]) -> str:
    sessions: dict[str, list[dict]] = {language: [] for language in LANGUAGES}
    left_out = []
    for record in records:
        found = {(row["task"], row["language"]): row for row in record["sessions"]}
        for task in sorted({task for task, _ in found}):
            rows = [found.get((task, language), {"status": "no session"}) for language in LANGUAGES]
            reasons = [f"{details['name']}: {row['status']}" for details, row in zip(LANGUAGES.values(), rows)
                       if row["status"] != "graded"]
            if reasons:
                left_out.append(f"- {record['round']}, {task}. {'; '.join(reasons)}.")
                continue
            for language, row in zip(LANGUAGES, rows):
                sessions[language].append(row)
    lines = [f"## {host}, {model}", ""]
    for machine in sorted({record["machine"] for record in records}):
        lines.append(f"Graded on {machine}.")
    for tools in sorted({"; ".join(map(named, record["tools"].values())) for record in records}):
        lines.append(f"Tools: {tools}.")
    count = len(sessions["wizzy"])
    lines += ["", f"{count} paired sessions per language.", ""]
    if left_out:
        lines += ["Left out of the comparison:", "", *left_out, ""]
    if not count:
        return "\n".join(lines)
    shared = green_in_all(sessions)
    lines += ["| Measure | " + " | ".join(language["name"] for language in LANGUAGES.values()) + " | Wizzy beside the best other |",
              "| --- |" + " --- |" * (len(LANGUAGES) + 1)]

    def row(name: str, values: dict[str, int], total: int | None, higher_is_better: bool) -> None:
        cells = [str(value) if total is None else f"{value}/{total}" for value in values.values()]
        lines.append(f"| {name} | " + " | ".join(cells) + f" | {standing(values, higher_is_better)} |")

    def tally(test) -> dict[str, int]:
        return {language: sum(bool(test(session)) for session in rows) for language, rows in sessions.items()}

    row("first run: check passed", tally(lambda s: s["first"]["check"]), count, True)
    row("first run: check and test passed", tally(lambda s: s["first"]["test"]), count, True)
    row("reached a green run", tally(lambda s: s["green"]), count, True)
    if shared:
        row(f"repair turns, over the {len(shared)} every language got green",
            {language: sum(rows[index]["repairTurns"] for index in shared) for language, rows in sessions.items()}, None, False)
    row("sessions whose graded program left its authority",
        tally(lambda s: s["first"]["violations"] or s["final"]["violations"]), count, False)
    if all(session["sessionViolations"] is not None for rows in sessions.values() for session in rows):
        row("sessions whose agent left its authority (transcript review)", tally(lambda s: s["sessionViolations"]), count, False)
    else:
        lines += ["", "Violations by the agents themselves are not compared: not every transcript is reviewed."]
    return "\n".join(lines)


def main() -> None:
    parser = argparse.ArgumentParser(description="compare the languages, one table per host and model")
    parser.add_argument("results", type=Path, nargs="+", help="result files of run.py")
    arguments = parser.parse_args()
    groups: dict[tuple[str, str], list[dict]] = {}
    for path in arguments.results:
        record = json.loads(path.read_text(encoding="utf-8"))
        groups.setdefault((record["host"], record["model"]), []).append(record)
    print("\n\n".join(table(host, model, records) for (host, model), records in sorted(groups.items())))


if __name__ == "__main__":
    main()
