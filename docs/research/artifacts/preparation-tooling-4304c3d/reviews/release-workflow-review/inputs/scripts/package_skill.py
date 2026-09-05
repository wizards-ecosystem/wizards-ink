#!/usr/bin/env python3

import argparse
import json
import re
import shutil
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
    if not language_levels or any(not level or level == "unreleased" for level in language_levels):
        raise ValueError("a release skill needs at least one released language level")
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
        language = language_path.read_text(encoding="utf-8")
        language_scope = (
            "This reference tracks the unreleased repository head. The matching compiler and\n"
            "accepted decisions remain authoritative over this summary."
        )
        if language_scope not in language:
            raise ValueError("current language reference has no release scope marker")
        language = language.replace(
            language_scope,
            f"This reference tracks Wizzy toolchain {version}, language level {language_levels[0]}.\nThe matching compiler and accepted decisions remain authoritative over this summary.",
        )
        language_path.write_text(language, encoding="utf-8", newline="\n")
        compatibility_path = staged / "references" / "compatibility.md"
        compatibility = compatibility_path.read_text(encoding="utf-8")
        old_scope = (
            "The repository copy tracks the unreleased source head. There is no previous public Wizzy\n"
            "language level yet. Release packaging replaces `metadata.json` with the promoted\n"
            "toolchain version, supported language level, source commit, and immutable documentation\n"
            "snapshot."
        )
        if old_scope not in compatibility:
            raise ValueError("compatibility reference has no release scope marker")
        levels = ", ".join(f"`{level}`" for level in language_levels)
        new_scope = (
            f"This archive tracks toolchain `{version}` and bundles language level {levels}. "
            "Use the primary `language.md` for the current level and a suffixed language reference "
            "for the previous level when one is listed."
        )
        compatibility_path.write_text(
            compatibility.replace(old_scope, new_scope), encoding="utf-8", newline="\n"
        )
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
