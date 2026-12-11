#!/usr/bin/env python3

import argparse
import json
import subprocess
import tempfile
import zipfile
from pathlib import Path

from agent_rehearsal_evidence import COMMIT
from release_artifacts import WORKFLOW
from release_version import parse_version


REPOSITORY = "wizards-ecosystem/wizards-ink"


def fetch_site(run_id: int, tag: str, commit: str, destination: Path) -> None:
    run = json.loads(subprocess.check_output([
        "gh", "run", "view", str(run_id), "--repo", REPOSITORY,
        "--json", "event,headSha,conclusion",
    ], text=True))
    if run != {"event": "push", "headSha": commit, "conclusion": "success"}:
        raise ValueError("expected a successful tag run at the reviewed source commit")

    with tempfile.TemporaryDirectory(prefix=".wizzy-release-site-", dir=destination.parent) as directory:
        stage = Path(directory)
        subprocess.run([
            "gh", "run", "download", str(run_id), "--repo", REPOSITORY,
            "--name", "wizzy-site", "--dir", str(stage),
        ], check=True)
        archive = stage / "wizzy-site.zip"
        reference = f"refs/tags/{tag}"
        subprocess.run([
            "gh", "attestation", "verify", str(archive), "--repo", REPOSITORY,
            "--cert-identity", f"https://github.com/{REPOSITORY}/{WORKFLOW}@{reference}",
            "--source-ref", reference, "--source-digest", commit,
            "--deny-self-hosted-runners",
        ], check=True)
        extracted = stage / "extracted"
        with zipfile.ZipFile(archive) as data:
            data.extractall(extracted)
        artifact = extracted / "dist"
        if set(extracted.iterdir()) != {artifact} or not (artifact / "index.html").is_file():
            raise ValueError("the publication archive must contain a single dist directory")
        artifact.rename(destination)


def main() -> None:
    parser = argparse.ArgumentParser(description="fetch a verified Wizzy release site")
    parser.add_argument("--run", required=True, type=int)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    if args.run < 1 or not args.tag.startswith("v"):
        parser.error("a positive workflow run ID and a version tag are required")
    if not COMMIT.fullmatch(args.commit):
        parser.error("--commit must be the reviewed 40-character source commit")
    if args.output.exists() or not args.output.parent.is_dir():
        parser.error("--output must be a new directory in an existing directory")
    try:
        parse_version(args.tag[1:])
        fetch_site(args.run, args.tag, args.commit, args.output)
    except (OSError, ValueError, subprocess.CalledProcessError, zipfile.BadZipFile) as error:
        parser.exit(1, f"fetch release site: {error}\n")
    print(f"Verified release site in {args.output}")


if __name__ == "__main__":
    main()
