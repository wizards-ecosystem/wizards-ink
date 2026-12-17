#!/usr/bin/env python3

import argparse
from pathlib import Path
import re
import shutil
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from package_release import package

NAME = "wizzy-language"
SKILL = "crates/wzi/skill/"
SITE = "https://wizzylang.org/"
BLOB = "https://github.com/wizards-ecosystem/wizards-ink/blob/main/"
SOURCES = {
    "SKILL.md": f"{SKILL}SKILL.md",
    "references/language.md": f"{SKILL}references/language.md",
    "references/tooling.md": f"{SKILL}references/tooling.md",
    "references/examples/idioms.wzi": "examples/site/idioms.wzi",
    "LICENSE-MIT": "LICENSE-MIT",
    "LICENSE-APACHE": "LICENSE-APACHE",
    "NOTICE": "NOTICE",
    "TRADEMARK.md": "TRADEMARK.md",
}
LINKS = {
    "docs/spec/README.md": f"{SITE}reference/spec.md",
    "docs/spec/16-actors.md": f"{SITE}reference/spec/16-actors.md",
    "docs/spec/prelude-inventory.md": f"{SITE}reference/spec/prelude-inventory.md",
    "examples/site/idioms.wzi": "examples/idioms.wzi",
}


def build(root: Path, output: Path) -> None:
    if sys.version_info < (3, 13):
        raise SystemExit("the reproducible website skill archive needs Python 3.13 or later")
    root = root.resolve()
    with tempfile.TemporaryDirectory() as temporary:
        staged = Path(temporary) / NAME
        for destination, source in SOURCES.items():
            original = root / source
            if not original.is_file() or original.resolve() != original:
                raise ValueError(f"skill input is missing or linked: {source}")
            target = staged / destination
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(original, target)

        skill = (staged / "SKILL.md").read_text(encoding="utf-8")
        match = re.match(r"\A---\n(.*?)\n---\n", skill, re.DOTALL)
        if not match or not re.search(rf"^name: {NAME}$", match[1], re.MULTILINE):
            raise ValueError(f"SKILL.md must name the {NAME} directory")

        reference = staged / "references" / "language.md"
        language = reference.read_text(encoding="utf-8")
        for source, target in LINKS.items():
            language = language.replace(f"]({BLOB}{source})", f"]({target})")
        if BLOB in language:
            raise ValueError("the website skill still links to the pre-release repository blob")
        language = language.replace(
            "This copy tracks the repository head; \x60wzi --version\x60 names its toolchain.",
            "This copy follows the Wizzy website; \x60wzi --version\x60 names your toolchain.",
            1,
        )
        reference.write_text(language, encoding="utf-8", newline="\n")
        package(staged, output, "zip")


def main() -> None:
    parser = argparse.ArgumentParser(description="package the unversioned Wizzy website skill")
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    build(args.root, args.output)


if __name__ == "__main__":
    main()
