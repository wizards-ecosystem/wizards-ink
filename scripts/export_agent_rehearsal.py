#!/usr/bin/env python3

import argparse
from pathlib import Path

from agent_rehearsal_evidence import digest, read_json, require
from validate_agent_rehearsal import (
    BOOTSTRAP_FIELDS, CLIENT_FIELDS, EVIDENCE_CLASS, SUMMARY_KIND, VALIDATION_SCOPE, WORKFLOW_FIELDS,
    canonical, commitment, exact, release_arguments, sha, text, trusted_skill,
    validate_record, validate_summary_bytes,
)


def reviewed_launch(root: Path, run: dict, files: dict, receipt: dict) -> dict:
    launch = run.get("launch")
    exact(launch, ("nonce", "sessionId", "promptSha256", "transcriptSha256"), "launch")
    session = launch["sessionId"]
    require(text(session) and session.strip() == session and sha(launch["nonce"]), "invalid launch identity")
    require(session == run["sessionId"], "launch session differs from reviewed run")
    transcript = files[run["transcriptFile"]]
    require(launch["promptSha256"] == files[run["promptFile"]] and launch["transcriptSha256"] == transcript,
            "launch does not bind this prompt and transcript")
    header = canonical({key: launch[key] for key in ("nonce", "sessionId", "promptSha256")})
    with (root / run["transcriptFile"]).open("rb") as stream:
        require(stream.read(len(header)) == header and stream.read(1), "missing launch header or transcript body")
    launch_hash = commitment(launch)
    require(receipt == {"launchSha256": launch_hash, "transcriptSha256": transcript,
                        "graderSha256": files[run["graderFile"]]}, "review does not bind launch, transcript and grader")
    return {"sessionSha256": commitment(session), "nonceSha256": commitment(launch["nonce"]),
            "launchSha256": launch_hash}


def reviewed_runs(root: Path, record: dict, record_hash: str, review: dict, aliases: dict, rows: list) -> list:
    exact(review, ("schemaVersion", "reviewerSessionId", "recordSha256", "approved", "freshUncoached", "sessions"),
          "review")
    require(type(review["schemaVersion"]) is int and review["schemaVersion"] == 1
            and review["approved"] is True and review["freshUncoached"] is True, "missing independent approval")
    require(review["recordSha256"] == record_hash, "review does not bind the private record")
    reviewer = review["reviewerSessionId"]
    require(text(reviewer) and reviewer == reviewer.strip(), "missing reviewer identity")
    sessions = review["sessions"]
    exact(sessions, (run["sessionId"] for run in record["runs"]), "reviewed session")
    require(reviewer not in sessions, "reviewer participated in rehearsal")
    for run, row in zip(record["runs"], rows, strict=True):
        row["host"] = aliases[run["host"]]["name"]
        row.update(reviewed_launch(root, run, record["files"], sessions[run["sessionId"]]))
    return rows


def public_clients(hosts: list, aliases: dict) -> list:
    exact(aliases, (host["name"] for host in hosts), "selected client")
    clients = []
    for host in hosts:
        selected = aliases[host["name"]]
        exact(selected, (*CLIENT_FIELDS, "identitySha256"), "client alias")
        identity = commitment({key: host[key] for key in CLIENT_FIELDS})
        require(selected["identitySha256"] == identity, "public client selection differs from reviewed identity")
        clients.append({"name": selected["name"], "clientVersion": selected["clientVersion"], "model": selected["model"],
                        "identitySha256": identity})
    return clients


def export_summary(record_path: Path, review_path: Path, clients_path: Path, output: Path, version: str,
                   commit: str, checkout: Path, levels: list[str], skill_sha256: str, repository: str) -> None:
    root = record_path.parent
    require(all(not path.resolve().is_relative_to(root.resolve()) for path in (review_path, clients_path, output)),
            "review, client selection and summary must stay outside private evidence")
    record_hash = digest(record_path)
    record = read_json(record_path)
    rows = []
    candidate = validate_record(record_path, version, commit, checkout, levels, skill_sha256, repository, outcomes=rows)
    require(digest(record_path) == record_hash, "private record changed during validation")
    review_hash = digest(review_path)
    review = read_json(review_path)
    aliases = read_json(clients_path)
    clients = public_clients(record["hosts"], aliases)
    runs = reviewed_runs(root, record, record_hash, review, aliases, rows)
    bootstrap = root / record["candidate"]["bootstrapFile"]
    items = read_json(bootstrap)["artifacts"]
    require(digest(bootstrap) == candidate["bootstrapManifestSha256"] and digest(review_path) == review_hash,
            "private inputs changed during export")
    summary = {
        "kind": SUMMARY_KIND, "schemaVersion": 1, "evidenceClass": EVIDENCE_CLASS, "validationScope": VALIDATION_SCOPE,
        "sourceCommit": commit, "version": version, "languageLevels": levels, "casesSha256": record["casesSha256"],
        "recordSha256": record_hash, "filesSha256": commitment(record["files"]), "reviewSha256": review_hash,
        "reviewerSessionSha256": commitment(review["reviewerSessionId"]), "clients": clients, "runs": runs,
        "expectedArtifacts": candidate["expectedArtifacts"],
        "candidateWorkflow": {key: candidate["candidateWorkflow"][key] for key in WORKFLOW_FIELDS},
        "bootstrapManifestSha256": candidate["bootstrapManifestSha256"], "compilerSha256": candidate["compilerSha256"],
        "bootstrap": {key: items[key] for key in BOOTSTRAP_FIELDS},
    }
    payload = canonical(summary)
    validate_summary_bytes(payload, version, commit, checkout, levels, skill_sha256, repository)
    output.parent.mkdir(parents=True, exist_ok=True)
    with output.open("xb") as stream:
        stream.write(payload)


def main() -> None:
    parser = argparse.ArgumentParser(description="validate a private rehearsal and export its reviewed public summary")
    release_arguments(parser)
    parser.add_argument("--record", type=Path, required=True)
    parser.add_argument("--review", type=Path, required=True)
    parser.add_argument("--clients", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    skill = trusted_skill(args.repository, args.version, args.levels, args.commit)
    export_summary(args.record, args.review, args.clients, args.output, args.version, args.commit,
                   args.repository, args.levels, skill, args.release_repository)


if __name__ == "__main__":
    main()
