#!/usr/bin/env python3

import argparse
import json
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

from package_release import package
from release_version import parse_version


COMMIT = re.compile(r"^[0-9a-f]{40}$")


def build_skill_archive(
    source: Path,
    output: Path,
    version: str,
    language_levels: list[str],
    source_commit: str,
) -> None:
    parse_version(version)
    if not language_levels or any(not level for level in language_levels):
        raise ValueError("a release skill needs at least one language level")
    if any(not re.fullmatch(r"[0-9A-Za-z.-]+", level) for level in language_levels):
        raise ValueError("language levels must be safe identifiers")
    if len(set(language_levels)) != len(language_levels):
        raise ValueError("supported language levels must be unique")
    if len(language_levels) > 2:
        raise ValueError("a skill may bundle only the current and immediately previous language levels")
    if not COMMIT.fullmatch(source_commit):
        raise ValueError("source commit must be a lowercase 40-character SHA")
    if not (source / "SKILL.md").is_file():
        raise ValueError(f"skill source has no SKILL.md: {source}")
    for previous in language_levels[1:]:
        if not (source / "references" / f"language-{previous}.md").is_file():
            raise ValueError(f"missing previous-level reference: language-{previous}.md")

    with tempfile.TemporaryDirectory() as temporary:
        staged = Path(temporary) / "wizzy-language"
        shutil.copytree(source, staged)
        language_path = staged / "references" / "language.md"
        generator = source.resolve().parents[1] / "scripts" / "generate_agent_reference.mjs"
        language = subprocess.run(
            ["node", str(generator), "--stdout"], check=True, capture_output=True, encoding="utf-8"
        ).stdout
        language_scope = "This copy tracks the repository head; `wzi --version` names its toolchain."
        if language_scope not in language:
            raise ValueError("current language reference has no release scope marker")
        language = language.replace(
            language_scope,
            f"This copy tracks Wizzy toolchain {version}, language level {language_levels[0]}.",
        )
        language_path.write_text(language, encoding="utf-8", newline="\n")
        metadata = {
            "skillVersion": version,
            "toolchainVersions": [version],
            "supportedLanguageLevels": language_levels,
            "canonicalSite": "https://wizzylang.org",
            "canonicalDocumentation": f"https://wizzylang.org/versions/{version}/llms.txt",
            "sourceCommit": source_commit,
        }
        (staged / "references" / "metadata.json").write_text(
            json.dumps(metadata, indent=2) + "\n", encoding="utf-8", newline="\n"
        )
        package(staged, output, "zip")


def main() -> None:
    parser = argparse.ArgumentParser(description="build the deterministic Wizzy skill archive")
    parser.add_argument("--version", required=True)
    parser.add_argument("--language-level", required=True, action="append", dest="language_levels")
    parser.add_argument("--commit", required=True)
    parser.add_argument("--source", type=Path, default=Path("skills/wizzy-language"))
    parser.add_argument("--output", type=Path, required=True)
    arguments = parser.parse_args()
    build_skill_archive(
        arguments.source,
        arguments.output,
        arguments.version,
        arguments.language_levels,
        arguments.commit,
    )


if __name__ == "__main__":
    main()
