"""Materialize verified source inputs and replay the bootstrap with Cargo offline.

Provision the host C toolchain and a musl C compiler before isolating the network.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib

import bootstrap_artifacts
import seed_hop
from toolchain import musl_compiler


RUST_RELEASE = "1.97.1"
# xz_hash entries from the 1.97.1 rustup channel manifest, dated 2026-07-16.
RUST = {
    "rustc-1.97.1-x86_64-unknown-linux-gnu.tar.xz": "9819d0a32d56bd339585319c80260e332779f5541fd66838ab7e016d6c814819",
    "cargo-1.97.1-x86_64-unknown-linux-gnu.tar.xz": "e1be5f5ff7f7f80ca506fb65770b759edbdc6d303781ed71c5de8ec8a8394779",
    "rust-std-1.97.1-x86_64-unknown-linux-gnu.tar.xz": "1c1e704ae80126b7de34f72ea2825f7fd01736dec20732faed47374b95282fba",
    "rust-std-1.97.1-x86_64-unknown-linux-musl.tar.xz": "51d83178680556f73a5fa8ad865b76a1ff541867445c00fc65dc67246bc2de66",
}


def digest(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def host_environment() -> dict[str, str]:
    """All a build takes from the host's environment: another setting would change its bytes and the reference's alike."""
    return {"PATH": os.environ["PATH"], "LC_ALL": "C.UTF-8"}


def musl_identity() -> dict:
    """The C compiler and headers that build Wasmtime's helper, which no archive of the seed holds."""
    env = host_environment()
    compiler = musl_compiler("x86_64-unknown-linux-musl", env)
    if compiler is None:
        raise ValueError("the component runtime needs a musl C compiler on PATH; install musl-tools")

    def ask(*args: str, source: str = "") -> str:
        return subprocess.run(
            [compiler, *args], env=env, input=source, capture_output=True, text=True, check=True,
        ).stdout.strip()

    headers = ask("-E", "-P", "-x", "c", "-", source="#include <stdint.h>\n#include <stdlib.h>\n#include <string.h>\n")
    programs = {name: Path(shutil.which(ask(f"-print-prog-name={name}"), path=env["PATH"])) for name in ("cc1", "as")}
    return {
        "version": ask("--version").splitlines()[0],
        "driver_sha256": digest(Path(shutil.which(compiler, path=env["PATH"]))),
        **{f"{name}_sha256": digest(path) for name, path in programs.items()},
        "headers_sha256": hashlib.sha256(headers.encode()).hexdigest(),
    }


def workflow_run() -> str | None:
    run = os.environ.get("GITHUB_RUN_ID")
    return f"{os.environ['GITHUB_SERVER_URL']}/{os.environ['GITHUB_REPOSITORY']}/actions/runs/{run}" if run else None


def refuse_cargo_config(out: Path) -> None:
    """Cargo reads the configuration of every directory above its own, whatever CARGO_HOME says."""
    for directory in out.resolve().parents:
        for name in ("config", "config.toml"):
            if (directory / ".cargo" / name).exists():
                raise ValueError(f"{directory / '.cargo' / name} would configure the replay; choose an output directory elsewhere")


def manifest_bytes(path: Path, expected_sha256: str) -> tuple[bytes, str]:
    if not re.fullmatch(r"[0-9a-f]{64}", expected_sha256):
        raise ValueError(f"expected a lowercase SHA-256 for {path}")
    raw = path.read_bytes()
    sha256 = hashlib.sha256(raw).hexdigest()
    if sha256 != expected_sha256:
        raise ValueError(f"manifest SHA-256 mismatch: {path}")
    return raw, sha256


def archive(entry: object, base: Path) -> Path:
    if not isinstance(entry, dict) or set(entry) != {"path", "sha256"}:
        raise ValueError("each archive needs only path and sha256")
    name, expected = entry["path"], entry["sha256"]
    if not isinstance(name, str) or not name or not isinstance(expected, str) or not re.fullmatch(r"[0-9a-f]{64}", expected):
        raise ValueError("invalid archive path or SHA-256")
    if Path(name).name != name:
        raise ValueError(f"expected an archive beside the manifest: {name}")
    path = base / name
    if path.is_symlink() or not path.is_file() or digest(path) != expected:
        raise ValueError(f"archive SHA-256 mismatch: {path}")
    return path


def extract(path: Path, destination: Path, expected: str) -> None:
    with tempfile.TemporaryFile(dir=destination.parent) as verified:
        checksum = hashlib.sha256()
        with path.open("rb") as archive_file:
            while chunk := archive_file.read(1 << 20):
                checksum.update(chunk)
                verified.write(chunk)
        if checksum.hexdigest() != expected:
            raise ValueError(f"archive changed before extraction: {path}")
        verified.seek(0)
        destination.mkdir()
        with tarfile.open(fileobj=verified, mode="r:*") as bundle:
            seen = set()
            for member in bundle:
                parts = Path(member.name).parts
                if (not parts or member.name.startswith("/") or ".." in parts
                        or not (member.isfile() or member.isdir() or member.issym() or member.islnk())):
                    raise ValueError(f"unsupported archive member: {member.name}")
                if member.isfile() and member.name in seen:
                    raise ValueError(f"duplicate archive member: {member.name}")
                seen.add(member.name)
                bundle.extract(member, destination, filter="data")


@dataclass(frozen=True)
class Inputs:
    path: Path
    sha256: str
    identity: dict
    source: Path
    vendor: Path
    vendor_sha256: str
    rust: tuple[Path, ...]

    def materialize(self, root: Path) -> None:
        extract(self.source, root / "source", self.identity["sha256"])
        pin = root / "source" / "rust-toolchain.toml"
        release = tomllib.loads(pin.read_text(encoding="utf-8"))["toolchain"]["channel"]
        if release != RUST_RELEASE:
            raise ValueError(f"no archive pins for Rust {release}")
        extract(self.vendor, root / "vendor", self.vendor_sha256)
        home = root / "cargo-home"
        home.mkdir()
        configure_cargo(home, root / "vendor")


def inputs(manifest_path: Path, *, expected_sha256: str) -> Inputs:
    manifest_path = manifest_path.resolve(strict=True)
    raw, sha256 = manifest_bytes(manifest_path, expected_sha256)
    manifest = json.loads(raw)
    fields = {"kind", "revision", "tree", "source", "vendor", "rust"}
    if not isinstance(manifest, dict) or set(manifest) != fields or manifest["kind"] != "wizzy-seed-inputs-v3":
        raise ValueError("invalid seed inputs manifest")
    if manifest["rust"] != RUST:
        raise ValueError("the Rust installers differ from the pinned toolchain")
    for key in ("revision", "tree"):
        if not isinstance(manifest[key], str) or not re.fullmatch(r"[0-9a-f]{40}", manifest[key]):
            raise ValueError(f"invalid Git {key}")
    base = manifest_path.parent
    source = archive(manifest["source"], base)
    identity = {
        "revision": manifest["revision"], "tree": manifest["tree"],
        "sha256": manifest["source"]["sha256"], "dirty": False,
    }
    vendor = archive(manifest["vendor"], base)
    rust = tuple(archive({"path": name, "sha256": sha}, base) for name, sha in RUST.items())
    return Inputs(manifest_path, sha256, identity, source, vendor, manifest["vendor"]["sha256"], rust)


def configure_cargo(home: Path, vendor: Path) -> None:
    (home / "config.toml").write_text(
        '[source.crates-io]\nreplace-with = "vendored-sources"\n'
        '[source.vendored-sources]\ndirectory = ' + json.dumps(str(vendor)) + '\n'
        '[net]\noffline = true\n', encoding="utf-8")


def install_rust(root: Path, rust: tuple[Path, ...]) -> dict[str, str]:
    prefix = root / "rust"
    for index, component in enumerate(rust):
        unpack = root / f"component-{index}"
        extract(component, unpack, RUST[component.name])
        entries = list(unpack.iterdir())
        if len(entries) != 1 or not entries[0].is_dir() or not (entries[0] / "install.sh").is_file():
            raise ValueError(f"expected one Rust component installer: {component}")
        subprocess.run(["sh", str(entries[0] / "install.sh"), f"--prefix={prefix}", "--disable-ldconfig"], check=True)
        shutil.rmtree(unpack)
    home = root / "home"
    home.mkdir()
    env = host_environment()
    env = {**env, "PATH": str(prefix / "bin") + os.pathsep + env["PATH"], "HOME": str(home), "CARGO_HOME": str(root / "cargo-home"), "CARGO_NET_OFFLINE": "true"}
    version = subprocess.check_output([str(prefix / "bin" / "rustc"), "-vV"], text=True, env=env)
    releases = [line.removeprefix("release: ") for line in version.splitlines() if line.startswith("release: ")]
    if releases != [RUST_RELEASE]:
        raise ValueError(f"installed rustc release {releases} does not match pin {RUST_RELEASE}")
    if not (prefix / "bin" / "cargo").is_file():
        raise ValueError("Rust archives did not install cargo")
    return env


@dataclass(frozen=True)
class PinnedManifest:
    path: Path
    sha256: str

    def inputs(self) -> Inputs:
        return inputs(self.path, expected_sha256=self.sha256)


@dataclass(frozen=True)
class Hop:
    inputs: Inputs
    header: dict
    expected: dict | None
    reference_sha256: str | None


def successors(seed: Inputs, reference: Path, hops: list[tuple[Inputs, PinnedManifest]], record: Inputs | None) -> list[Hop]:
    previous = bootstrap_artifacts.read_manifest(reference)
    if previous.get("source") != seed.identity:
        raise ValueError("seed source differs from the clean bootstrap reference")
    parent_hash = digest(reference)
    parent_inputs = seed.sha256
    revisions = {seed.identity["revision"]}
    plan = []
    steps = [*hops, (record, None)] if record else hops
    for bundle, baseline in steps:
        revision = bundle.identity["revision"]
        if revision in revisions:
            raise ValueError(f"repeated compiler revision in the seed chain: {revision}")
        revisions.add(revision)
        parent = {
            "revision": previous["source"]["revision"],
            "reference_sha256": parent_hash,
            "inputs_sha256": parent_inputs,
            "compiler": previous["artifacts"]["B"],
            "toolchain": previous["artifacts"]["toolchain"],
        }
        header = {"kind": "wizzy-compiler-hop-v1", "parent": parent, "source": bundle.identity,
                  "inputs_sha256": bundle.sha256}
        if baseline is None:
            plan.append(Hop(bundle, header, None, None))
            break
        raw, parent_hash = manifest_bytes(baseline.path, baseline.sha256)
        previous = json.loads(raw)
        if not isinstance(previous, dict) or not isinstance(previous.get("artifacts"), dict):
            raise ValueError(f"missing hop artifacts: {baseline.path}")
        if previous != {**header, "artifacts": previous["artifacts"]}:
            raise ValueError(f"hop does not match its inputs and predecessor: {baseline.path}")
        parent_inputs = bundle.sha256
        plan.append(Hop(bundle, header, previous["artifacts"], parent_hash))
    return plan


def verify_replay(root: Path, receipt: dict) -> None:
    def retained(path: Path, expected: str) -> Path:
        if bootstrap_artifacts.fingerprint(path)["sha256"] != expected:
            raise ValueError(f"record changed during replay: {path}")
        return path

    seed = root / "bootstrap"
    manifest = bootstrap_artifacts.read_manifest(retained(seed / "manifest.json", receipt["bootstrap_sha256"]))
    if receipt["reference_sha256"] is not None:
        reference = retained(root / "reference.json", receipt["reference_sha256"])
        if manifest["artifacts"] != bootstrap_artifacts.expected(reference):
            raise ValueError("the rebuilt seed differs from the bootstrap reference")
    bootstrap_artifacts.verify_products(seed, manifest)
    bootstrap_artifacts.verify_sources(root / "source", manifest["artifacts"])
    if bootstrap_artifacts.standard_fingerprint(seed / "toolchain") != manifest["artifacts"]["toolchain"]:
        raise ValueError("the installed standard sources differ from the bootstrap manifest")
    for index, entry in enumerate(receipt["hops"], 1):
        directory = root / f"hop-{index}"
        record = retained(directory / "hop.json", entry["rebuilt_sha256"])
        seed_hop.verify_products(directory, json.loads(record.read_bytes()), entry)


def replay(manifest_path: Path, out: Path, reference: PinnedManifest | None, *, manifest_sha256: str,
           hops: list[tuple[PinnedManifest, PinnedManifest]], record: PinnedManifest | None) -> None:
    """Without a reference the replay only records the artifacts it built, for another host to compare."""
    if reference is None and (hops or record):
        raise ValueError("a hop needs the bootstrap reference it follows")
    seed = inputs(manifest_path, expected_sha256=manifest_sha256)
    out = out.absolute()
    if out.exists() or out.is_symlink():
        raise ValueError(f"output already exists: {out}")
    out.parent.mkdir(parents=True, exist_ok=True)
    refuse_cargo_config(out)
    with tempfile.TemporaryDirectory(prefix=f".{out.name}-", dir=out.parent) as temporary:
        root = Path(temporary) / "replay"
        root.mkdir()
        plan, against = [], []
        if reference is not None:
            baseline = root / "reference.json"
            baseline.write_bytes(manifest_bytes(reference.path, reference.sha256)[0])
            plan = successors(seed, baseline, [(bundle.inputs(), ref) for bundle, ref in hops],
                              record.inputs() if record else None)
            against = ["--against", str(baseline)]
        seed.materialize(root)
        env = install_rust(root, seed.rust)
        previous = root / "bootstrap"
        subprocess.run([sys.executable, "scripts/verify.py", "bootstrap", "--out", str(previous), *against], cwd=root / "source", env=env, check=True)
        receipt = {
            "kind": "wizzy-seed-replay-v3",
            "source": seed.identity,
            "vendor_sha256": seed.vendor_sha256,
            "rust": RUST,
            "musl": musl_identity(),
            "system": platform.platform(),
            "run": workflow_run(),
            "seed_sha256": seed.sha256,
            "reference_sha256": reference.sha256 if reference else None,
            "bootstrap_sha256": digest(previous / "manifest.json"),
            "artifacts": bootstrap_artifacts.expected(previous / "manifest.json"),
            "hops": [],
        }
        for index, hop in enumerate(plan, 1):
            directory = root / f"hop-{index}"
            directory.mkdir()
            hop.inputs.materialize(directory)
            home = directory / "cargo-home"
            artifacts, host = seed_hop.rebuild(
                previous, directory, {**env, "CARGO_HOME": str(home)}, hop.header["parent"], hop.expected,
            )
            manifest = directory / "hop.json"
            data = {**hop.header, "artifacts": artifacts}
            manifest.write_text(json.dumps(data, sort_keys=True, indent=2) + "\n", encoding="utf-8")
            receipt["hops"].append({
                "source": hop.inputs.identity, "reference_sha256": hop.reference_sha256,
                "rebuilt_sha256": digest(manifest), **host,
            })
            configure_cargo(home, out / directory.name / "vendor")
            previous = directory
        if digest(seed.path) != seed.sha256 or (reference and digest(reference.path) != reference.sha256):
            raise ValueError("the seed or reference manifest changed during replay")
        if any(digest(hop.inputs.path) != hop.inputs.sha256 for hop in plan):
            raise ValueError("a successor manifest changed during replay")
        for (_, retained), hop in zip(hops, plan):
            if digest(retained.path) != hop.reference_sha256:
                raise ValueError(f"a hop reference changed during replay: {retained.path}")
        verify_replay(root, receipt)
        (root / "replay.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
        configure_cargo(root / "cargo-home", out / "vendor")
        root.rename(out)
    print(f"offline bootstrap replay: {out}")
    if record:
        print(f"new hop reference: {out / f'hop-{len(plan)}' / 'hop.json'}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, required=True, help="seed inputs manifest")
    parser.add_argument("--manifest-sha256", required=True, help="independently retained SHA-256 of --manifest")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--against", type=Path, help="reference bootstrap manifest")
    mode.add_argument("--record-only", action="store_true", help="retain a clean host's result for comparison elsewhere")
    parser.add_argument("--against-sha256", help="independently retained SHA-256 of --against")
    parser.add_argument("--hop", nargs=4, action="append", default=[],
                        metavar=("INPUTS", "INPUTS_SHA256", "REFERENCE", "REFERENCE_SHA256"),
                        help="rebuild a successor using independently retained input and reference hashes")
    parser.add_argument("--record-hop", nargs=2, metavar=("INPUTS", "INPUTS_SHA256"),
                        help="record a new successor using its independently retained input hash")
    parser.add_argument("--out", type=Path, required=True, help="new replay directory")
    args = parser.parse_args()
    if (args.against is None) != (args.against_sha256 is None):
        parser.error("--against and --against-sha256 must be given together")
    if args.record_only and (args.hop or args.record_hop):
        parser.error("a hop needs --against and --against-sha256")
    reference = PinnedManifest(args.against, args.against_sha256) if args.against else None
    hops = [(PinnedManifest(Path(path), pin), PinnedManifest(Path(ref), ref_pin))
            for path, pin, ref, ref_pin in args.hop]
    record = PinnedManifest(Path(args.record_hop[0]), args.record_hop[1]) if args.record_hop else None
    try:
        replay(args.manifest, args.out, reference,
               manifest_sha256=args.manifest_sha256, hops=hops, record=record)
    except (OSError, ValueError, KeyError, tarfile.TarError, subprocess.CalledProcessError) as error:
        print(f"seed replay failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
