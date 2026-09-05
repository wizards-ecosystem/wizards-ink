#!/usr/bin/env python3

import argparse
import re
from dataclasses import dataclass


# SemVer 2.0.0 grammar: https://semver.org/#backusnaur-form-grammar-for-valid-semver-versions
_NUMBER = r"(?:0|[1-9][0-9]*)"
_PRERELEASE = rf"(?:{_NUMBER}|[0-9]*[A-Za-z-][0-9A-Za-z-]*)"
_SEMVER = re.compile(
    rf"{_NUMBER}\.{_NUMBER}\.{_NUMBER}"
    rf"(?:-(?P<prerelease>{_PRERELEASE}(?:\.{_PRERELEASE})*))?"
    r"(?:\+(?P<build>[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?"
)


@dataclass(frozen=True)
class Version:
    value: str
    prerelease: str | None
    build: str | None


def parse_version(value: str) -> Version:
    match = _SEMVER.fullmatch(value) if isinstance(value, str) else None
    if match is None:
        raise ValueError(f"invalid semantic version: {value}")
    return Version(value, match["prerelease"], match["build"])


def release_identity(tag: str, manifest_version: str) -> Version:
    if not tag.startswith("v"):
        raise ValueError("release tag must start with v")
    version = parse_version(tag[1:])
    if version.value != manifest_version:
        raise ValueError(f"tag {tag} does not name manifest version {manifest_version}")
    return version


def main() -> None:
    parser = argparse.ArgumentParser(description="validate the exact manifest version and prospective release tag")
    parser.add_argument("--tag", required=True)
    parser.add_argument("--version", required=True)
    arguments = parser.parse_args()
    version = release_identity(arguments.tag, arguments.version)
    print("true" if version.prerelease is not None else "false")


if __name__ == "__main__":
    main()
