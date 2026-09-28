import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

import fuzz_matrix
from fuzz_matrix import (
    TARGETS,
    _afl_findings,
    _afl_stats,
    _command_passed,
    _harness_evidence,
    build_command,
    cargo_configuration_policy,
    cmin_command,
    core_pattern_policy,
    fuzz_command,
    reset_directory,
    run_controlled,
    run_matrix,
    controlled_environment,
    source_manifest,
    tmin_command,
    validate_manifest,
    validate_output,
    validate_seed_inventory,
    validate_targets,
)


LINUX = sys.platform == "linux"


def write_executable(path, source):
    path.write_text(source, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)


FAKE_CARGO = (
    "#!/usr/bin/env python3\n"
    "import hashlib, os, pathlib, stat, sys, time\n"
    "args = sys.argv[1:]\n"
    "if args == ['afl', '--version']:\n"
    "    print('cargo-afl 0.18.2 (AFL++ version test)')\n"
    "    sys.exit(0)\n"
    "if args[:2] == ['afl', 'build']:\n"
    "    target = args[args.index('--bin') + 1]\n"
    "    binary = pathlib.Path(os.environ['CARGO_TARGET_DIR']) / "
    "'debug' / target\n"
    "    binary.parent.mkdir(parents=True, exist_ok=True)\n"
    "    binary.write_text(\"#!/usr/bin/env python3\\n"
    "import hashlib, sys\\n"
    "print(hashlib.sha256(sys.stdin.buffer.read()).hexdigest())\\n\")\n"
    "    binary.chmod(binary.stat().st_mode | stat.S_IXUSR)\n"
    "    sys.exit(0)\n"
    "if args[:2] == ['afl', 'cmin']:\n"
    "    source = pathlib.Path(args[args.index('-i') + 1])\n"
    "    minimized = pathlib.Path(args[args.index('-o') + 1])\n"
    "    minimized.mkdir()\n"
    "    first = sorted(source.iterdir())[0]\n"
    "    (minimized / first.name).write_bytes(first.read_bytes())\n"
    "    print('corpus-minimization-complete')\n"
    "    sys.exit(0)\n"
    "if args[:2] == ['afl', 'fuzz']:\n"
    "    output = pathlib.Path(args[args.index('-o') + 1]) / 'default'\n"
    "    output.mkdir(parents=True, exist_ok=True)\n"
    "    (output / 'crashes').mkdir()\n"
    "    (output / 'hangs').mkdir()\n"
    "    if True:\n"
    "        (output / 'fuzzer_stats').write_text('run_time : 1\\n"
    "execs_done : 1\\nsaved_crashes : 0\\nsaved_hangs : 0\\n')\n"
    "    print('bounded-fuzz-complete')\n"
    "    sys.exit(0)\n"
    "sys.exit(91)\n"
)


def install_fake_afl(directory, root):
    tools = Path(directory) / "tools"
    tools.mkdir()
    fake_cargo = tools / "cargo"
    write_executable(fake_cargo, FAKE_CARGO)
    write_executable(tools / "rustc", "#!/bin/sh\necho fixture-rustc\n")
    environment = dict(os.environ)
    environment["PATH"] = str(tools) + os.pathsep + environment.get("PATH", "")
    environment["CARGO_HOME"] = str(Path(root) / "target" / "cargo-home")
    return fake_cargo, environment


def tracked_corpus_digests(root):
    corpus = Path(root) / "fuzz" / "corpus"
    return {
        path.relative_to(corpus).as_posix(): hashlib.sha256(
            path.read_bytes()
        ).hexdigest()
        for path in sorted(corpus.rglob("*"))
        if path.is_file()
    }


def make_repository(root):
    root = Path(root)
    (root / "fuzz" / "fuzz_targets").mkdir(parents=True)
    manifest = [
        "[package]",
        'name = "test-fuzz"',
        'version = "0.0.0"',
        'edition = "2024"',
        "",
        "[workspace]",
        'members = ["."]',
        "",
    ]
    for target in TARGETS:
        manifest.extend(
            [
                "[[bin]]",
                f'name = "{target}"',
                f'path = "fuzz_targets/{target}.rs"',
                "test = false",
                "doc = false",
                "bench = false",
                "",
            ]
        )
        (root / "fuzz" / "fuzz_targets" / f"{target}.rs").write_text(
            "fn main() {}\n", encoding="utf-8"
        )
        (root / "fuzz" / "corpus" / target).mkdir(parents=True)
        (root / "fuzz" / "regressions" / target).mkdir(parents=True)
        for index in range(3):
            (root / "fuzz" / "corpus" / target / f"seed-{index}").write_bytes(
                f"corpus-{target}-{index}".encode("ascii")
            )
    (root / "fuzz" / "Cargo.toml").write_text("\n".join(manifest), encoding="utf-8")
    (root / "fuzz" / "Cargo.lock").write_text("version = 4\n", encoding="utf-8")
    (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    (root / "Cargo.lock").write_text("version = 4\n", encoding="utf-8")
    (root / "rust-toolchain.toml").write_text(
        '[toolchain]\nchannel = "stable"\n', encoding="utf-8"
    )
    (root / ".gitignore").write_text(
        "/target/\n/fuzz/target/\nfuzz/generated/\n", encoding="utf-8"
    )
    inventory = {"version": 1, "targets": {}}
    for target in TARGETS:
        entries = []
        for index in range(3):
            path = root / "fuzz" / "corpus" / target / f"seed-{index}"
            entries.append(
                {
                    "encoding": fuzz_matrix.TARGET_SEED_ENCODINGS[target],
                    "origins": [f"fuzz/fuzz_targets/{target}.rs"],
                    "path": path.name,
                    "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
                    "shape": f"test-shape-{index}",
                }
            )
        inventory["targets"][target] = entries
    (root / "fuzz" / "corpus" / "inventory.json").write_text(
        json.dumps(inventory, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    subprocess.run(
        ["git", "init", "-q"],
        cwd=root,
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


class ValidationTests(unittest.TestCase):
    def test_controlled_environment_strips_ambient_fuzzer_controls(self):
        environment = {
            "PATH": "/tools",
            "HOME": "/home/test",
            "AFL_EXIT_WHEN_DONE": "1",
            "AFL_CUSTOM_MUTATOR_LIBRARY": "/uncontrolled.so",
            "AFL_I_DONT_CARE_ABOUT_MISSING_CRASHES": "1",
            "RUSTFLAGS": "-C panic=abort",
        }
        controlled = controlled_environment(environment, "/tmp/fuzz-target")
        self.assertEqual(controlled["AFL_NO_UI"], "1")
        self.assertEqual(controlled["CARGO_NET_OFFLINE"], "true")
        self.assertNotIn("AFL_EXIT_WHEN_DONE", controlled)
        self.assertNotIn("AFL_CUSTOM_MUTATOR_LIBRARY", controlled)
        self.assertNotIn("AFL_I_DONT_CARE_ABOUT_MISSING_CRASHES", controlled)
        self.assertNotIn("RUSTFLAGS", controlled)

    def test_cargo_configuration_policy_binds_only_repository_config(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "checkout"
            root.mkdir()
            make_repository(root)
            config = root / ".cargo" / "config.toml"
            config.parent.mkdir()
            config.write_text("[build]\nincremental = false\n", encoding="utf-8")
            cargo_home = root / "target" / "cargo-home"

            # A developer's home above the temporary directory may hold its own
            # Cargo configuration, so the search stops at the directory the test owns.
            policy = cargo_configuration_policy(
                root, {"CARGO_HOME": str(cargo_home)}, [root.parent]
            )

            self.assertEqual(policy["cargo_home"], str(cargo_home.resolve()))
            self.assertTrue(policy["cargo_home_evidence_local"])
            self.assertEqual(policy["external_config_policy"], "must-be-absent")
            self.assertTrue(
                all(item["status"] == "absent" for item in policy["external_config"])
            )
            self.assertEqual(
                policy["repository_config"][0]["sha256"],
                hashlib.sha256(config.read_bytes()).hexdigest(),
            )
            self.assertEqual(policy["repository_config"][1]["status"], "absent")

    def test_cargo_configuration_policy_rejects_unbound_config(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "checkout"
            root.mkdir()
            make_repository(root)
            cargo_home = root / "target" / "cargo-home"
            cargo_home.mkdir(parents=True)
            (cargo_home / "config.toml").write_text(
                "[build]\nrustflags = ['--cfg', 'unbound']\n", encoding="utf-8"
            )
            with self.assertRaisesRegex(ValueError, "cargo-home"):
                cargo_configuration_policy(
                    root, {"CARGO_HOME": str(cargo_home)}, [root.parent]
                )

        with tempfile.TemporaryDirectory() as directory:
            parent = Path(directory) / "parent"
            root = parent / "checkout"
            root.mkdir(parents=True)
            make_repository(root)
            ancestor_config = parent / ".cargo" / "config"
            ancestor_config.parent.mkdir()
            ancestor_config.write_text(
                "[build]\nrustc-wrapper = '/unbound/wrapper'\n", encoding="utf-8"
            )
            with self.assertRaisesRegex(ValueError, r"parent[\\/]\.cargo[\\/]config"):
                cargo_configuration_policy(
                    root,
                    {"CARGO_HOME": str(parent / "cargo-home")},
                    [root.parent, parent.parent],
                )

    def test_core_pattern_policy_rejects_piped_crash_handlers(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "core_pattern"
            path.write_text("core.%p\n", encoding="ascii")
            policy = core_pattern_policy(path)
            self.assertEqual(policy["pattern"], "core.%p")
            self.assertEqual(
                policy["sha256"], hashlib.sha256(path.read_bytes()).hexdigest()
            )

            path.write_text("|/usr/lib/systemd/systemd-coredump %P\n", encoding="ascii")
            with self.assertRaisesRegex(ValueError, "pipes crashes"):
                core_pattern_policy(path)

    def test_target_list_is_closed_and_has_no_duplicates(self):
        self.assertEqual(validate_targets(TARGETS), TARGETS)
        with self.assertRaisesRegex(ValueError, "unknown fuzz target"):
            validate_targets(["../lexer"])
        with self.assertRaisesRegex(ValueError, "must not be repeated"):
            validate_targets(["lexer", "lexer"])
        with self.assertRaisesRegex(ValueError, "at least one"):
            validate_targets([])

    def test_output_must_be_a_child_of_target(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            self.assertEqual(
                validate_output(root, root / "target" / "fuzz-matrix"),
                root / "target" / "fuzz-matrix",
            )
            self.assertEqual(
                validate_output(root, Path("target") / "relative-matrix"),
                root / "target" / "relative-matrix",
            )
            for invalid in (
                root,
                root / "target",
                root.parent / "elsewhere",
                root / "target" / "matrix" / ".." / ".." / "outside",
            ):
                with self.subTest(invalid=invalid):
                    with self.assertRaises(ValueError):
                        validate_output(root, invalid)

    def test_output_links_are_rejected_without_touching_their_destinations(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            controlled = root / "target"
            controlled.mkdir()
            destinations = (
                controlled / "valuable",
                root.parent / f"outside-{root.name}",
            )
            try:
                for destination in destinations:
                    destination.mkdir()
                    sentinel = destination / "sentinel"
                    sentinel.write_text("preserve", encoding="utf-8")
                    link = controlled / "fuzz-matrix"
                    try:
                        link.symlink_to(destination, target_is_directory=True)
                    except OSError as error:
                        self.skipTest(f"directory links are unavailable: {error}")
                    with self.subTest(destination=destination):
                        with self.assertRaisesRegex(
                            ValueError, "non-link proper child"
                        ):
                            validate_output(root, link)
                        with self.assertRaisesRegex(
                            ValueError, "symbolic link or junction"
                        ):
                            reset_directory(link, controlled)
                        self.assertEqual(
                            sentinel.read_text(encoding="utf-8"), "preserve"
                        )
                    link.unlink()
                    sentinel.unlink()
                    destination.rmdir()
            finally:
                for destination in destinations:
                    if destination.exists():
                        for child in destination.iterdir():
                            child.unlink()
                        destination.rmdir()

    def test_output_rejects_an_intermediate_link(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            controlled = root / "target"
            controlled.mkdir()
            destination = root / "other"
            destination.mkdir()
            link = controlled / "linked-parent"
            try:
                link.symlink_to(destination, target_is_directory=True)
            except OSError as error:
                self.skipTest(f"directory links are unavailable: {error}")
            with self.assertRaisesRegex(ValueError, "non-link proper child"):
                validate_output(root, link / "matrix")
            link.unlink()
            controlled.rmdir()
            controlled.symlink_to(destination, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "non-link proper child"):
                validate_output(root, root / "target" / "matrix")

    def test_manifest_must_name_the_complete_fixed_matrix_in_order(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            make_repository(root)
            self.assertEqual(
                validate_manifest(root), (root / "fuzz" / "Cargo.toml").resolve()
            )
            manifest = root / "fuzz" / "Cargo.toml"
            original = manifest.read_text(encoding="utf-8")
            manifest.write_text(
                original.replace(
                    'name = "compiler_budgets"', 'name = "extra"'
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "must exactly match"):
                validate_manifest(root)

            manifest.write_text(
                original.replace(
                    'path = "fuzz_targets/parser.rs"',
                    'path = "fuzz_targets/lexer.rs"',
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "parser must bind only"):
                validate_manifest(root)

    def test_seed_inventory_binds_distinct_shapes_to_every_corpus_file(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            make_repository(root)
            inventory = validate_seed_inventory(root)
            self.assertEqual(set(inventory), set(TARGETS))
            self.assertTrue(
                all(len(entries) == 3 for entries in inventory.values())
            )

            path = root / "fuzz" / "corpus" / "inventory.json"
            document = json.loads(path.read_text(encoding="utf-8"))
            document["targets"]["lexer"][1]["shape"] = document["targets"][
                "lexer"
            ][0]["shape"]
            path.write_text(
                json.dumps(document, indent=2, sort_keys=True) + "\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "unique nonempty shapes"):
                validate_seed_inventory(root)

    def test_repository_seed_inventory_matches_the_tracked_corpora(self):
        root = Path(__file__).resolve().parent.parent
        inventory = validate_seed_inventory(root)
        self.assertEqual(
            {target: len(entries) for target, entries in inventory.items()},
            {
                "lexer": 6,
                "parser": 6,
                "formatter_idempotence": 6,
                "checker_rollback": 6,
                "bytecode_validator": 4,
                "backend_differential": 7,
                "compiler_budgets": 6,
            },
        )
        self.assertEqual(
            sum(
                (root / "fuzz" / "corpus" / target / name).stat().st_size
                for target, entries in inventory.items()
                for name in entries
            ),
            10_887,
        )

    def test_seed_inventory_rejects_changed_and_unlisted_seed_bytes(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            make_repository(root)
            seed = root / "fuzz" / "corpus" / "parser" / "seed-0"
            seed.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "digest differs"):
                validate_seed_inventory(root)

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            make_repository(root)
            (root / "fuzz" / "corpus" / "parser" / "unlisted").write_bytes(
                b"extra"
            )
            with self.assertRaisesRegex(ValueError, "paths differ"):
                validate_seed_inventory(root)


class CommandTests(unittest.TestCase):
    def test_commands_use_cargo_afl_and_controlled_paths(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            manifest = root / "fuzz" / "Cargo.toml"
            input_dir = root / "target" / "matrix" / "input"
            output_dir = root / "target" / "matrix" / "output"
            binary = root / "target" / "matrix" / "build" / "debug" / "lexer"
            seed = input_dir / "seed"
            minimized = output_dir / "minimized"
            self.assertEqual(
                build_command(manifest, "lexer"),
                [
                    "cargo",
                    "afl",
                    "build",
                    "--manifest-path",
                    str(manifest),
                    "--locked",
                    "--bin",
                    "lexer",
                ],
            )
            self.assertEqual(
                fuzz_command(input_dir, output_dir, binary, 17),
                [
                    "cargo",
                    "afl",
                    "fuzz",
                    "-i",
                    str(input_dir),
                    "-o",
                    str(output_dir),
                    "-s",
                    "1",
                    "-Z",
                    "-m",
                    "none",
                    "-t",
                    "30000+",
                    "-V",
                    "17",
                    "--",
                    str(binary),
                ],
            )
            self.assertEqual(
                cmin_command(input_dir, output_dir, binary),
                [
                    "cargo",
                    "afl",
                    "cmin",
                    "-i",
                    str(input_dir),
                    "-o",
                    str(output_dir),
                    "-m",
                    "none",
                    "-t",
                    "30000",
                    "--",
                    str(binary),
                ],
            )
            self.assertEqual(
                tmin_command(seed, minimized, binary, "crashes"),
                [
                    "cargo",
                    "afl",
                    "tmin",
                    "-i",
                    str(seed),
                    "-o",
                    str(minimized),
                    "-m",
                    "none",
                    "-t",
                    "30000",
                    "--",
                    str(binary),
                ],
            )
            hang_command = tmin_command(seed, minimized, binary, "hangs")
            self.assertEqual(hang_command[hang_command.index("-H")], "-H")
            with self.assertRaisesRegex(ValueError, "unknown AFL finding kind"):
                tmin_command(seed, minimized, binary, "queue")

    def test_minimization_suggests_tmin_only_for_retained_findings(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            evidence = root / "target" / "matrix"
            target_root = evidence / "targets" / "lexer"
            binary = evidence / "build" / "debug" / "lexer"
            finding = (
                target_root
                / "afl-output"
                / "default"
                / "crashes"
                / "id:000001"
            )
            finding.parent.mkdir(parents=True)
            finding.write_bytes(b"crash")
            matching_hang = (
                target_root / "afl-output" / "default" / "hangs" / "id:000002"
            )
            matching_hang.parent.mkdir()
            matching_hang.write_bytes(b"crash")
            digest = hashlib.sha256(b"crash").hexdigest()
            findings = [
                {
                    "kind": "crashes",
                    "path": finding.relative_to(evidence).as_posix(),
                    "sha256": digest,
                },
                {
                    "kind": "hangs",
                    "path": matching_hang.relative_to(evidence).as_posix(),
                    "sha256": digest,
                },
            ]

            suggested = fuzz_matrix.suggested_minimization_commands(
                root,
                binary,
                findings,
                target_root,
                evidence,
                {"PATH": "/controlled"},
            )

            self.assertNotIn("cmin", suggested)
            self.assertEqual(len(suggested["tmin"]), 2)
            command = suggested["tmin"][0]
            self.assertEqual(
                command["finding"], finding.relative_to(evidence).as_posix()
            )
            self.assertEqual(command["argv"][3:5], ["-i", str(finding)])
            self.assertTrue((evidence / command["output_parent"]).is_dir())
            self.assertNotEqual(
                suggested["tmin"][0]["argv"][6], suggested["tmin"][1]["argv"][6]
            )
            self.assertNotIn("-H", suggested["tmin"][0]["argv"])
            self.assertIn("-H", suggested["tmin"][1]["argv"])


class EvidenceFileTests(unittest.TestCase):
    def test_source_manifest_uses_git_files_and_excludes_ignored_outputs(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            make_repository(root)
            relevant = root / "fuzz" / "new-source.rs"
            relevant.write_text("fn retained() {}\n", encoding="utf-8")
            ignored = root / "fuzz" / "generated" / "large-output"
            ignored.parent.mkdir()
            ignored.write_bytes(b"ignored")

            manifest = source_manifest(root)

            self.assertIn(".gitignore", manifest["files"])
            self.assertIn("fuzz/new-source.rs", manifest["files"])
            self.assertNotIn("fuzz/generated/large-output", manifest["files"])

    def test_source_manifest_binds_root_cargo_configuration(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            make_repository(root)
            cargo_config = root / ".cargo" / "config.toml"
            cargo_config.parent.mkdir()
            cargo_config.write_text(
                "[build]\nrustflags = ['--cfg', 'first']\n", encoding="utf-8"
            )

            before = source_manifest(root)
            cargo_config.write_text(
                "[build]\nrustflags = ['--cfg', 'second']\n", encoding="utf-8"
            )
            after = source_manifest(root)

            self.assertIn(".cargo/config.toml", before["files"])
            self.assertNotEqual(before["sha256"], after["sha256"])

    def test_source_manifest_rejects_a_source_link(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            make_repository(root)
            destination = root / "outside-source"
            destination.write_text("outside", encoding="utf-8")
            link = root / "fuzz" / "linked-source.rs"
            try:
                link.symlink_to(destination)
            except OSError as error:
                self.skipTest(f"file links are unavailable: {error}")
            with self.assertRaisesRegex(ValueError, "symbolic link or junction"):
                source_manifest(root)
            self.assertEqual(destination.read_text(encoding="utf-8"), "outside")

    def test_afl_stats_are_bounded_unique_and_show_executions(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "afl-output"
            stats = output / "default" / "fuzzer_stats"
            stats.parent.mkdir(parents=True)
            stats.write_text(
                "run_time : 300\nexecs_done : 17\n"
                "saved_crashes : 0\nsaved_hangs : 0\n"
                "unknown_field : retained-only-in-digest\n",
                encoding="utf-8",
            )
            evidence = _afl_stats(output, root, 300)
            self.assertEqual(
                evidence["duration"],
                {"requested_seconds": 300, "run_time_seconds": 300},
            )
            self.assertEqual(evidence["fields"]["execs_done"], "17")
            self.assertEqual(evidence["fields"]["saved_crashes"], "0")
            self.assertEqual(evidence["fields"]["saved_hangs"], "0")
            self.assertNotIn("unknown_field", evidence["fields"])
            self.assertEqual(
                evidence["sha256"], hashlib.sha256(stats.read_bytes()).hexdigest()
            )

            stats.write_text(
                "execs_done : 1\nsaved_crashes : 0\nsaved_hangs : 0\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "integer run_time"):
                _afl_stats(output, root, 1)
            stats.write_text(
                "run_time : 4\nexecs_done : 1\n"
                "saved_crashes : 0\nsaved_hangs : 0\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "shorter than the requested 5"):
                _afl_stats(output, root, 5)

            for invalid in (
                "run_time : 1\nexecs_done : 0\n"
                "saved_crashes : 0\nsaved_hangs : 0\n",
                "run_time : 1\nexecs_done : +1\n"
                "saved_crashes : 0\nsaved_hangs : 0\n",
                "run_time : 1\nexecs_done : 1\nexecs_done : 2\n"
                "saved_crashes : 0\nsaved_hangs : 0\n",
                "run_time : 1\nexecs_done 1\n"
                "saved_crashes : 0\nsaved_hangs : 0\n",
            ):
                with self.subTest(invalid=invalid):
                    stats.write_text(invalid, encoding="utf-8")
                    with self.assertRaises(ValueError):
                        _afl_stats(output, root, 1)

            for nonzero in ("saved_crashes", "saved_hangs"):
                stats.write_text(
                    (
                        "run_time : 1\nexecs_done : 1\n"
                        "saved_crashes : 0\nsaved_hangs : 0\n"
                    ).replace(f"{nonzero} : 0", f"{nonzero} : 1"),
                    encoding="utf-8",
                )
                self.assertEqual(_afl_stats(output, root, 1)["fields"][nonzero], "1")
            stats.write_text(
                "run_time : 1\nexecs_done : 1\nsaved_crashes : 0\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "integer saved_hangs"):
                _afl_stats(output, root, 1)

            stats.write_bytes(b"run_time : 1\n" + b"x" * (64 * 1024))
            with self.assertRaisesRegex(ValueError, "exceeds"):
                _afl_stats(output, root, 1)

    def test_afl_stats_reject_a_link_without_reading_its_destination(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "afl-output"
            stats = output / "default" / "fuzzer_stats"
            stats.parent.mkdir(parents=True)
            outside = root / "outside-stats"
            outside.write_text(
                "run_time : 1\nexecs_done : 99\n", encoding="utf-8"
            )
            try:
                stats.symlink_to(outside)
            except OSError as error:
                self.skipTest(f"file links are unavailable: {error}")
            with self.assertRaisesRegex(ValueError, "symbolic link or junction"):
                _afl_stats(output, root, 1)
            self.assertEqual(
                outside.read_text(encoding="utf-8"),
                "run_time : 1\nexecs_done : 99\n",
            )

    @unittest.skipUnless(LINUX, "FIFOs and executable bits are POSIX evidence")
    def test_findings_and_harnesses_must_be_regular_non_link_files(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "afl-output"
            stats = output / "default" / "fuzzer_stats"
            stats.parent.mkdir(parents=True)
            os.mkfifo(stats)
            with self.assertRaisesRegex(ValueError, "regular non-link"):
                _afl_stats(output, root, 1)
            stats.unlink()
            crashes = output / "default" / "crashes"
            crashes.mkdir()
            with self.assertRaisesRegex(ValueError, "missing its hangs directory"):
                _afl_findings(output, root)
            (output / "default" / "hangs").mkdir()
            finding = crashes / "id:000002"
            finding.write_bytes(b"crash")
            first_finding = crashes / "id:000001"
            first_finding.write_bytes(b"first-crash")
            readme_named_finding = crashes / "README-hidden"
            readme_named_finding.write_bytes(b"not metadata")
            (crashes / "README.txt").write_bytes(b"AFL metadata")
            hang = output / "default" / "hangs" / "id:000003"
            hang.write_bytes(b"hang")
            unrelated = output / "other" / "crashes"
            unrelated.mkdir(parents=True)
            (unrelated / "not-an-afl-finding").write_bytes(b"unrelated")
            evidence = _afl_findings(output, root)
            self.assertEqual(
                [item["path"] for item in evidence],
                [
                    "afl-output/default/crashes/README-hidden",
                    "afl-output/default/crashes/id:000001",
                    "afl-output/default/crashes/id:000002",
                    "afl-output/default/hangs/id:000003",
                ],
            )

            first_finding.unlink()
            readme_named_finding.unlink()
            (crashes / "README.txt").unlink()
            hang.unlink()
            finding.unlink()
            os.mkfifo(finding)
            with self.assertRaisesRegex(ValueError, "regular non-link"):
                _afl_findings(output, root)
            finding.unlink()
            outside = root / "outside-finding"
            outside.write_bytes(b"outside")
            finding.symlink_to(outside)
            with self.assertRaisesRegex(ValueError, "symbolic link or junction"):
                _afl_findings(output, root)
            finding.unlink()

            build = root / "build"
            build.mkdir()
            harness = build / "lexer"
            harness.write_text("#!/bin/sh\n", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "executable"):
                _harness_evidence(harness, build, root)
            harness.chmod(harness.stat().st_mode | stat.S_IXUSR)
            harness_evidence = _harness_evidence(harness, build, root)
            self.assertEqual(
                harness_evidence["sha256"],
                hashlib.sha256(harness.read_bytes()).hexdigest(),
            )
            harness.unlink()
            harness.symlink_to(outside)
            with self.assertRaisesRegex(ValueError, "symbolic link or junction"):
                _harness_evidence(harness, build, root)


@unittest.skipUnless(LINUX, "the AFL runner uses Linux process groups")
class ControlledProcessTests(unittest.TestCase):
    def test_abnormal_exit_is_captured_with_its_log_digest(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "abnormal.log"
            result = run_controlled(
                [
                    sys.executable,
                    "-c",
                    "import os, signal; os.kill(os.getpid(), signal.SIGKILL)",
                ],
                directory,
                os.environ,
                log,
                5,
            )
            self.assertEqual(result["termination_signal"], signal.SIGKILL)
            self.assertFalse(result["timed_out"])
            self.assertEqual(result["log_sha256"], hashlib.sha256(b"").hexdigest())

    def test_large_output_is_fully_drained_but_only_the_cap_is_retained(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "bounded.log"
            result = run_controlled(
                [
                    sys.executable,
                    "-c",
                    "import sys; sys.stdout.buffer.write(b'x' * (2 * 1024 * 1024))",
                ],
                directory,
                os.environ,
                log,
                5,
                log_limit_bytes=127,
            )
            self.assertEqual(result["exit_code"], 0)
            self.assertFalse(result["timed_out"])
            self.assertEqual(result["log_bytes_total"], 2 * 1024 * 1024)
            self.assertEqual(result["log_bytes_retained"], 127)
            self.assertEqual(log.stat().st_size, 127)
            self.assertTrue(result["log_truncated"])
            self.assertFalse(_command_passed(result))

    def test_timeout_stops_the_process_group_and_its_descendant(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            heartbeat = root / "heartbeat"
            descendant = root / "descendant.py"
            descendant.write_text(
                "import signal, sys, time\n"
                "signal.signal(signal.SIGTERM, signal.SIG_IGN)\n"
                "with open(sys.argv[1], 'ab', buffering=0) as output:\n"
                "    while True:\n"
                "        output.write(b'x')\n"
                "        time.sleep(0.01)\n",
                encoding="utf-8",
            )
            helper = root / "helper.py"
            helper.write_text(
                "import signal, subprocess, sys, time\n"
                "child = subprocess.Popen([sys.executable, sys.argv[1], sys.argv[2]])\n"
                "print(child.pid, flush=True)\n"
                "signal.signal(signal.SIGTERM, signal.SIG_IGN)\n"
                "while True: time.sleep(1)\n",
                encoding="utf-8",
            )
            log = root / "timeout.log"
            result = run_controlled(
                [sys.executable, str(helper), str(descendant), str(heartbeat)],
                root,
                os.environ,
                log,
                0.2,
                termination_grace_seconds=0.1,
            )
            self.assertTrue(result["timed_out"])
            self.assertTrue(result["process_group_cleanup_required"])
            self.assertTrue(result["forced_process_group_cleanup"])
            child_pid = int(log.read_text(encoding="utf-8").strip())
            size = heartbeat.stat().st_size
            time.sleep(0.1)
            self.assertEqual(heartbeat.stat().st_size, size)
            state = Path(f"/proc/{child_pid}/stat")
            if state.exists():
                self.assertEqual(state.read_text(encoding="utf-8").split()[2], "Z")

    def test_successful_parent_with_a_graceful_descendant_is_not_clean(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            heartbeat = root / "heartbeat"
            descendant = root / "descendant.py"
            descendant.write_text(
                "import sys, time\n"
                "with open(sys.argv[1], 'ab', buffering=0) as output:\n"
                "    while True:\n"
                "        output.write(b'x')\n"
                "        time.sleep(0.01)\n",
                encoding="utf-8",
            )
            helper = root / "helper.py"
            helper.write_text(
                "import subprocess, sys, time\n"
                "subprocess.Popen([sys.executable, sys.argv[1], sys.argv[2]])\n"
                "time.sleep(0.1)\n",
                encoding="utf-8",
            )
            result = run_controlled(
                [sys.executable, str(helper), str(descendant), str(heartbeat)],
                root,
                os.environ,
                root / "child.log",
                5,
                termination_grace_seconds=0.5,
            )
            self.assertEqual(result["exit_code"], 0)
            self.assertTrue(result["process_group_cleanup_required"])
            self.assertFalse(result["forced_process_group_cleanup"])
            self.assertFalse(_command_passed(result))
            size = heartbeat.stat().st_size
            time.sleep(0.1)
            self.assertEqual(heartbeat.stat().st_size, size)

    def run_leader_with_descendant(
        self, root, descendant_source, group_drain_grace_seconds
    ):
        heartbeat = root / "heartbeat"
        ready = root / "ready"
        descendant = root / "descendant.py"
        descendant.write_text(descendant_source, encoding="utf-8")
        leader = root / "leader.py"
        leader.write_text(
            "import pathlib, subprocess, sys, time\n"
            "subprocess.Popen([sys.executable, sys.argv[1], sys.argv[2], sys.argv[3]])\n"
            "while not pathlib.Path(sys.argv[3]).exists():\n"
            "    time.sleep(0.005)\n",
            encoding="utf-8",
        )
        result = run_controlled(
            [sys.executable, str(leader), str(descendant), str(heartbeat), str(ready)],
            root,
            os.environ,
            root / "leader.log",
            10,
            termination_grace_seconds=0.2,
            group_drain_grace_seconds=group_drain_grace_seconds,
        )
        return result, heartbeat

    def test_descendant_exiting_within_the_drain_grace_is_a_voluntary_drain(self):
        with tempfile.TemporaryDirectory() as directory:
            result, _ = self.run_leader_with_descendant(
                Path(directory),
                "import pathlib, sys, time\n"
                "pathlib.Path(sys.argv[2]).write_text('ready')\n"
                "time.sleep(0.3)\n",
                2.0,
            )
            drain = result["process_group_drain"]
            self.assertEqual(result["exit_code"], 0)
            self.assertEqual(drain["grace_seconds"], 2.0)
            self.assertTrue(drain["members_at_leader_exit"])
            self.assertTrue(drain["drained_within_grace"])
            self.assertGreater(drain["drain_seconds"], 0)
            self.assertLess(drain["drain_seconds"], 2.0)
            self.assertFalse(result["process_group_cleanup_required"])
            self.assertFalse(result["forced_process_group_cleanup"])
            self.assertTrue(_command_passed(result))

    def test_empty_group_at_leader_exit_drains_immediately(self):
        with tempfile.TemporaryDirectory() as directory:
            result = run_controlled(
                [sys.executable, "-c", "print('done')"],
                directory,
                os.environ,
                Path(directory) / "empty.log",
                5,
            )
            drain = result["process_group_drain"]
            self.assertEqual(
                drain["grace_seconds"], fuzz_matrix.PROCESS_GROUP_DRAIN_GRACE_SECONDS
            )
            self.assertTrue(drain["drained_within_grace"])
            self.assertLess(drain["drain_seconds"], drain["grace_seconds"])
            self.assertTrue(_command_passed(result))

    def test_descendant_outliving_the_drain_grace_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            started = time.monotonic()
            result, heartbeat = self.run_leader_with_descendant(
                Path(directory),
                "import pathlib, sys, time\n"
                "pathlib.Path(sys.argv[2]).write_text('ready')\n"
                "with open(sys.argv[1], 'ab', buffering=0) as output:\n"
                "    for _ in range(500):\n"
                "        output.write(b'x')\n"
                "        time.sleep(0.01)\n",
                0.2,
            )
            self.assertLess(time.monotonic() - started, 4.0)
            drain = result["process_group_drain"]
            self.assertEqual(result["exit_code"], 0)
            self.assertTrue(drain["members_at_leader_exit"])
            self.assertFalse(drain["drained_within_grace"])
            self.assertIsNone(drain["drain_seconds"])
            self.assertTrue(result["process_group_cleanup_required"])
            self.assertFalse(result["forced_process_group_cleanup"])
            self.assertFalse(_command_passed(result))
            self.assertIn(
                "process group outlived the 0.2-second drain grace; "
                "required process-group cleanup",
                fuzz_matrix._command_failure_reason("leader", result),
            )
            size = heartbeat.stat().st_size
            time.sleep(0.1)
            self.assertEqual(heartbeat.stat().st_size, size)

    def test_descendant_ignoring_termination_after_the_grace_is_killed(self):
        with tempfile.TemporaryDirectory() as directory:
            result, heartbeat = self.run_leader_with_descendant(
                Path(directory),
                "import pathlib, signal, sys, time\n"
                "signal.signal(signal.SIGTERM, signal.SIG_IGN)\n"
                "pathlib.Path(sys.argv[2]).write_text('ready')\n"
                "with open(sys.argv[1], 'ab', buffering=0) as output:\n"
                "    while True:\n"
                "        output.write(b'x')\n"
                "        time.sleep(0.01)\n",
                0.2,
            )
            drain = result["process_group_drain"]
            self.assertEqual(result["exit_code"], 0)
            self.assertFalse(drain["drained_within_grace"])
            self.assertTrue(result["process_group_cleanup_required"])
            self.assertTrue(result["forced_process_group_cleanup"])
            self.assertFalse(_command_passed(result))
            self.assertIn(
                "required forced process-group cleanup",
                fuzz_matrix._command_failure_reason("leader", result),
            )
            size = heartbeat.stat().st_size
            time.sleep(0.1)
            self.assertEqual(heartbeat.stat().st_size, size)

    def test_escaped_descendant_cannot_hold_the_log_reader_open(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            heartbeat = root / "escaped-heartbeat"
            pid_file = root / "escaped-pid"
            descendant = root / "escaped.py"
            descendant.write_text(
                "import signal, sys, time\n"
                "signal.signal(signal.SIGTERM, signal.SIG_IGN)\n"
                "with open(sys.argv[1], 'ab', buffering=0) as output:\n"
                "    while True:\n"
                "        output.write(b'x')\n"
                "        time.sleep(0.01)\n",
                encoding="utf-8",
            )
            helper = root / "escape-helper.py"
            helper.write_text(
                "import pathlib, signal, subprocess, sys, time\n"
                "child = subprocess.Popen(\n"
                "    [sys.executable, sys.argv[1], sys.argv[2]],\n"
                "    start_new_session=True,\n"
                ")\n"
                "pathlib.Path(sys.argv[3]).write_text(str(child.pid))\n"
                "signal.signal(signal.SIGTERM, signal.SIG_IGN)\n"
                "while True: time.sleep(1)\n",
                encoding="utf-8",
            )
            child_pid = None
            try:
                started = time.monotonic()
                result = run_controlled(
                    [
                        sys.executable,
                        str(helper),
                        str(descendant),
                        str(heartbeat),
                        str(pid_file),
                    ],
                    root,
                    os.environ,
                    root / "escaped.log",
                    0.5,
                    termination_grace_seconds=0.1,
                    stream_drain_timeout_seconds=0.1,
                )
                elapsed = time.monotonic() - started
                child_pid = int(pid_file.read_text(encoding="utf-8"))
                self.assertLess(elapsed, 2.0)
                self.assertTrue(result["timed_out"])
                self.assertTrue(result["stream_drain_timed_out"])
                self.assertIn("output pipe remained open", result["stream_error"])
                self.assertFalse(_command_passed(result))
                size = heartbeat.stat().st_size
                time.sleep(0.1)
                self.assertGreater(heartbeat.stat().st_size, size)
            finally:
                if child_pid is not None:
                    try:
                        os.kill(child_pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
            if heartbeat.exists():
                size = heartbeat.stat().st_size
                time.sleep(0.1)
                self.assertEqual(heartbeat.stat().st_size, size)


@unittest.skipUnless(LINUX, "the AFL runner uses Linux process groups")
class MatrixTests(unittest.TestCase):
    def test_fake_afl_build_replay_and_fuzz_produce_a_stable_report(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "checkout"
            root.mkdir()
            make_repository(root)
            regression = root / "fuzz" / "regressions" / "lexer" / "fixed-input"
            regression.write_bytes(b"retained-regression")
            tracked_corpus = tracked_corpus_digests(root)
            fake_cargo, environment = install_fake_afl(directory, root)
            output = root / "target" / "fuzz-matrix"
            report = run_matrix(
                root,
                output,
                targets=["lexer"],
                fuzz_seconds=1,
                build_timeout_seconds=5,
                replay_timeout_seconds=5,
                fuzz_timeout_slack_seconds=1,
                environment=environment,
            )
            self.assertEqual(report["status"], "pass")
            self.assertEqual(report["schema_version"], 4)
            self.assertFalse(report["configuration"]["complete_matrix"])
            self.assertEqual(
                report["python"],
                {
                    "executable": sys.executable,
                    "python3_on_controlled_path": shutil.which(
                        "python3",
                        path=report["configuration"]["controlled_environment"][
                            "PATH"
                        ],
                    ),
                    "version": platform.python_version(),
                },
            )
            self.assertEqual(
                report["configuration"]["process_group_drain_grace_seconds"],
                fuzz_matrix.PROCESS_GROUP_DRAIN_GRACE_SECONDS,
            )
            for command in (
                report["targets"][0]["build"],
                report["targets"][0]["corpus_minimization"],
                report["targets"][0]["fuzz"],
                *(
                    run
                    for replay in report["targets"][0]["replay_records"]
                    for run in replay["runs"]
                ),
            ):
                self.assertEqual(
                    command["process_group_drain"]["grace_seconds"],
                    fuzz_matrix.PROCESS_GROUP_DRAIN_GRACE_SECONDS,
                )
                self.assertTrue(command["process_group_drain"]["drained_within_grace"])
            self.assertTrue(report["provenance"]["sources_stable"])
            self.assertEqual(
                report["provenance"]["source_sha256"],
                report["provenance"]["source_sha256_after"],
            )
            cargo_configuration = report["configuration"]["cargo_configuration"]
            self.assertTrue(cargo_configuration["stable"])
            self.assertEqual(
                cargo_configuration["before"], cargo_configuration["after"]
            )
            self.assertTrue(
                cargo_configuration["before"]["cargo_home_evidence_local"]
            )
            self.assertTrue(
                all(
                    item["status"] == "absent"
                    for item in cargo_configuration["before"]["external_config"]
                )
            )
            target = report["targets"][0]
            self.assertEqual(target["status"], "pass")
            self.assertEqual(
                target["afl_stats"]["duration"],
                {"requested_seconds": 1, "run_time_seconds": 1},
            )
            self.assertEqual(target["afl_stats"]["fields"]["execs_done"], "1")
            self.assertEqual(len(target["build"]["harness"]["sha256"]), 64)
            self.assertTrue(target["build"]["harness"]["executable"])
            self.assertEqual(len(target["seeds"]), 4)
            corpus_digests = {
                seed["sha256"] for seed in target["seeds"] if seed["kind"] == "corpus"
            }
            regression_digests = {
                seed["sha256"]
                for seed in target["seeds"]
                if seed["kind"] == "regressions"
            }
            self.assertEqual(len(regression_digests), 1)
            self.assertTrue(
                all(
                    seed["cmin_staged"] is not None
                    for seed in target["seeds"]
                    if seed["kind"] == "corpus"
                )
            )
            self.assertTrue(
                all(
                    seed["cmin_staged"] is None
                    for seed in target["seeds"]
                    if seed["kind"] == "regressions"
                )
            )
            self.assertEqual(len(target["replay_records"]), 4)
            self.assertTrue(
                all(
                    len(replay["runs"]) == 2
                    for replay in target["replay_records"]
                )
            )
            self.assertTrue(
                all(
                    replay["outputs_deterministic"]
                    for replay in target["replay_records"]
                )
            )
            for replay in target["replay_records"]:
                for run in replay["runs"]:
                    self.assertEqual(run["cwd"], str(root.resolve()))
                    self.assertEqual(
                        run["environment"],
                        report["configuration"]["controlled_environment"],
                    )
                    self.assertEqual(
                        run["argv"],
                        [str(output / target["build"]["harness"]["path"])],
                    )
                    self.assertTrue(Path(run["stdin"]).is_file())
            self.assertEqual(target["findings"], [])
            suggested = target["suggested_minimization_commands"]
            self.assertEqual(suggested["execution_status"], "not-run")
            self.assertEqual(
                suggested["environment"],
                report["configuration"]["controlled_environment"],
            )
            self.assertNotIn("replay", suggested)
            self.assertNotIn("cmin", suggested)
            minimization = target["corpus_minimization"]
            self.assertEqual(minimization["status"], "pass")
            self.assertTrue(_command_passed(minimization))
            self.assertEqual(minimization["argv"][:3], ["cargo", "afl", "cmin"])
            self.assertEqual(minimization["cwd"], str(root.resolve()))
            self.assertEqual(
                minimization["environment"],
                report["configuration"]["controlled_environment"],
            )
            self.assertEqual(
                (output / minimization["log"]).read_text(encoding="utf-8"),
                "corpus-minimization-complete\n",
            )
            cmin_argv = minimization["argv"]
            cmin_input = Path(cmin_argv[cmin_argv.index("-i") + 1])
            cmin_output = Path(cmin_argv[cmin_argv.index("-o") + 1])
            self.assertEqual(cmin_output, output / minimization["output"]["path"])
            self.assertTrue(cmin_output.is_relative_to(output / "targets" / "lexer"))
            cmin_digests = {path.name for path in cmin_input.iterdir()}
            self.assertEqual(cmin_digests, corpus_digests)
            self.assertTrue(regression_digests.isdisjoint(cmin_digests))
            self.assertEqual(minimization["input"]["file_count"], 3)
            self.assertEqual(
                {entry["sha256"] for entry in minimization["input"]["files"]},
                corpus_digests,
            )
            self.assertTrue(minimization["input_unchanged"])
            self.assertEqual(minimization["output"]["file_count"], 1)
            self.assertEqual(
                minimization["output"]["files"][0]["sha256"],
                hashlib.sha256(
                    next(cmin_output.iterdir()).read_bytes()
                ).hexdigest(),
            )
            self.assertTrue(minimization["output_subset_of_input"])
            self.assertEqual(len(minimization["output"]["sha256"]), 64)
            fuzz_argv = target["fuzz"]["argv"]
            fuzz_input = Path(fuzz_argv[fuzz_argv.index("-i") + 1])
            self.assertEqual(
                {path.name for path in fuzz_input.iterdir()},
                corpus_digests | regression_digests,
            )
            self.assertEqual(suggested["tmin"], [])
            self.assertEqual(tracked_corpus_digests(root), tracked_corpus)
            retained = json.loads(
                (output / "execution.json").read_text(encoding="utf-8")
            )
            self.assertEqual(retained, report)
            self.assertEqual(regression.read_bytes(), b"retained-regression")

            valid_fake_cargo = fake_cargo.read_text(encoding="utf-8")
            finding_fake_cargo = valid_fake_cargo.replace(
                "    (output / 'crashes').mkdir()\n",
                "    (output / 'crashes').mkdir()\n"
                "    (output / 'crashes' / 'id:000001').write_bytes(b'crash')\n",
            ).replace("saved_crashes : 0", "saved_crashes : 1")
            fake_cargo.write_text(finding_fake_cargo, encoding="utf-8")
            finding_run = run_matrix(
                root,
                root / "target" / "finding-run",
                targets=["lexer"],
                fuzz_seconds=1,
                build_timeout_seconds=5,
                replay_timeout_seconds=5,
                fuzz_timeout_slack_seconds=1,
                environment=environment,
            )
            finding_target = finding_run["targets"][0]
            self.assertEqual(finding_run["status"], "fail")
            self.assertEqual(finding_target["status"], "fail")
            self.assertEqual(
                finding_target["afl_stats"]["fields"]["saved_crashes"], "1"
            )
            self.assertEqual(len(finding_target["findings"]), 1)
            self.assertEqual(
                finding_target["findings"][0]["kind"], "crashes"
            )
            self.assertEqual(
                len(finding_target["suggested_minimization_commands"]["tmin"]), 1
            )
            self.assertEqual(
                finding_target["suggested_minimization_commands"]["tmin"][0][
                    "finding"
                ],
                finding_target["findings"][0]["path"],
            )

            mismatched_finding_fake_cargo = finding_fake_cargo.replace(
                "saved_crashes : 1", "saved_crashes : 0"
            )
            fake_cargo.write_text(mismatched_finding_fake_cargo, encoding="utf-8")
            mismatched_finding_run = run_matrix(
                root,
                root / "target" / "mismatched-finding-run",
                targets=["lexer"],
                fuzz_seconds=1,
                build_timeout_seconds=5,
                replay_timeout_seconds=5,
                fuzz_timeout_slack_seconds=1,
                environment=environment,
            )
            mismatched_target = mismatched_finding_run["targets"][0]
            self.assertEqual(mismatched_finding_run["status"], "fail")
            self.assertEqual(
                mismatched_finding_run["failure"]["stage"],
                "target:lexer:afl-evidence",
            )
            self.assertIn(
                "saved_crashes reports 0, but 1 crashes finding file(s) were retained",
                mismatched_finding_run["failure"]["reason"],
            )
            self.assertEqual(len(mismatched_target["findings"]), 1)
            self.assertEqual(
                len(mismatched_target["suggested_minimization_commands"]["tmin"]),
                1,
            )

            abnormal_finding_fake_cargo = finding_fake_cargo.replace(
                "    print('bounded-fuzz-complete')\n    sys.exit(0)\n",
                "    print('bounded-fuzz-complete')\n    sys.exit(7)\n",
            )
            fake_cargo.write_text(abnormal_finding_fake_cargo, encoding="utf-8")
            abnormal_finding_run = run_matrix(
                root,
                root / "target" / "abnormal-finding-run",
                targets=["lexer"],
                fuzz_seconds=1,
                build_timeout_seconds=5,
                replay_timeout_seconds=5,
                fuzz_timeout_slack_seconds=1,
                environment=environment,
            )
            abnormal_target = abnormal_finding_run["targets"][0]
            self.assertEqual(abnormal_finding_run["status"], "fail")
            self.assertEqual(
                abnormal_finding_run["failure"]["stage"], "target:lexer:fuzz"
            )
            self.assertIn(
                "exited with code 7", abnormal_finding_run["failure"]["reason"]
            )
            self.assertEqual(len(abnormal_target["findings"]), 1)
            self.assertEqual(
                len(abnormal_target["suggested_minimization_commands"]["tmin"]), 1
            )
            self.assertEqual(
                abnormal_target["additional_failures"][0]["stage"],
                "target:lexer:afl-evidence",
            )
            self.assertIn(
                "AFL retained 1 crash or hang finding(s)",
                abnormal_target["additional_failures"][0]["reason"],
            )

            missing_output_fake_cargo = valid_fake_cargo.replace(
                "if args[:2] == ['afl', 'fuzz']:\n",
                "if args[:2] == ['afl', 'fuzz']:\n"
                "    print('fuzz failed before creating output')\n"
                "    sys.exit(9)\n",
            )
            fake_cargo.write_text(missing_output_fake_cargo, encoding="utf-8")
            missing_output_run = run_matrix(
                root,
                root / "target" / "missing-output-run",
                targets=["lexer"],
                fuzz_seconds=1,
                build_timeout_seconds=5,
                replay_timeout_seconds=5,
                fuzz_timeout_slack_seconds=1,
                environment=environment,
            )
            missing_output_target = missing_output_run["targets"][0]
            self.assertEqual(missing_output_run["status"], "fail")
            self.assertEqual(
                missing_output_run["failure"]["stage"], "target:lexer:fuzz"
            )
            self.assertIn(
                "exited with code 9", missing_output_run["failure"]["reason"]
            )
            self.assertEqual(missing_output_target["findings"], [])
            self.assertEqual(
                missing_output_target["additional_failures"][0]["stage"],
                "target:lexer:afl-evidence",
            )
            self.assertIn(
                "AFL output is missing its crashes directory",
                missing_output_target["additional_failures"][0]["reason"],
            )
            fake_cargo.write_text(valid_fake_cargo, encoding="utf-8")

            short_run = run_matrix(
                root,
                root / "target" / "short-run",
                targets=["lexer"],
                fuzz_seconds=2,
                build_timeout_seconds=5,
                replay_timeout_seconds=5,
                fuzz_timeout_slack_seconds=1,
                environment=environment,
            )
            self.assertEqual(short_run["status"], "fail")
            self.assertEqual(
                short_run["failure"]["stage"], "target:lexer:afl-evidence"
            )
            self.assertIn(
                "run_time 1 seconds is shorter than the requested 2 seconds",
                short_run["failure"]["reason"],
            )

            fake_cargo.write_text(
                valid_fake_cargo.replace("run_time : 1\\n", ""),
                encoding="utf-8",
            )
            missing_run_time = run_matrix(
                root,
                root / "target" / "missing-run-time",
                targets=["lexer"],
                fuzz_seconds=1,
                build_timeout_seconds=5,
                replay_timeout_seconds=5,
                fuzz_timeout_slack_seconds=1,
                environment=environment,
            )
            self.assertEqual(missing_run_time["status"], "fail")
            self.assertEqual(
                missing_run_time["failure"]["stage"],
                "target:lexer:afl-evidence",
            )
            self.assertIn(
                "requires an integer run_time", missing_run_time["failure"]["reason"]
            )
            fake_cargo.write_text(valid_fake_cargo, encoding="utf-8")

            fake_cargo.write_text(
                fake_cargo.read_text(encoding="utf-8").replace(
                    "    if True:\n", "    if False:\n"
                ),
                encoding="utf-8",
            )
            missing_stats = run_matrix(
                root,
                root / "target" / "missing-stats",
                targets=["lexer"],
                fuzz_seconds=1,
                build_timeout_seconds=5,
                replay_timeout_seconds=5,
                fuzz_timeout_slack_seconds=1,
                environment=environment,
            )
            self.assertEqual(missing_stats["status"], "fail")
            self.assertEqual(missing_stats["targets"][0]["status"], "fail")
            self.assertEqual(
                missing_stats["targets"][0]["failure"]["stage"],
                "target:lexer:afl-evidence",
            )
            self.assertIn(
                "missing AFL fuzzer_stats", missing_stats["failure"]["reason"]
            )
            self.assertTrue(missing_stats["provenance"]["sources_stable"])

            with mock.patch.object(
                fuzz_matrix,
                "stage_seeds",
                side_effect=RuntimeError("injected staging failure"),
            ):
                staging_failure = run_matrix(
                    root,
                    root / "target" / "staging-failure",
                    targets=["lexer"],
                    fuzz_seconds=1,
                    build_timeout_seconds=5,
                    replay_timeout_seconds=5,
                    fuzz_timeout_slack_seconds=1,
                    environment=environment,
                )
            self.assertEqual(staging_failure["status"], "fail")
            self.assertEqual(staging_failure["targets"][0]["status"], "fail")
            self.assertEqual(
                staging_failure["failure"]["stage"], "target:lexer:stage-seeds"
            )
            self.assertIn(
                "injected staging failure", staging_failure["failure"]["reason"]
            )
            self.assertTrue(staging_failure["provenance"]["sources_stable"])

            fake_cargo.write_text(
                fake_cargo.read_text(encoding="utf-8").replace(
                    "cargo-afl 0.18.2", "cargo-afl 0.18.3"
                ),
                encoding="utf-8",
            )
            rejected = run_matrix(
                root,
                root / "target" / "wrong-version",
                targets=["lexer"],
                fuzz_seconds=1,
                build_timeout_seconds=5,
                replay_timeout_seconds=5,
                fuzz_timeout_slack_seconds=1,
                environment=environment,
            )
            self.assertEqual(rejected["status"], "fail")
            self.assertEqual(rejected["targets"], [])
            self.assertEqual(rejected["failure"]["stage"], "tool-versions")
            self.assertTrue(rejected["provenance"]["sources_stable"])

    def test_corpus_minimization_failures_stop_the_target_before_fuzzing(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "checkout"
            root.mkdir()
            make_repository(root)
            tracked_corpus = tracked_corpus_digests(root)
            fake_cargo, environment = install_fake_afl(directory, root)
            valid_fake_cargo = fake_cargo.read_text(encoding="utf-8")
            successful_cmin = (
                "    print('corpus-minimization-complete')\n    sys.exit(0)\n"
            )
            first_copy = (
                "    (minimized / first.name).write_bytes(first.read_bytes())\n"
            )
            cases = (
                (
                    "nonzero-exit",
                    valid_fake_cargo.replace(
                        successful_cmin,
                        "    print('cmin refused')\n    sys.exit(5)\n",
                    ),
                    5,
                    ["cargo afl cmin failed: exited with code 5"],
                ),
                (
                    "timeout",
                    valid_fake_cargo.replace(
                        "    minimized.mkdir()\n",
                        "    print('cmin stalled', flush=True)\n"
                        "    time.sleep(30)\n",
                    ),
                    0.5,
                    ["cargo afl cmin failed: timed out; required process-group"],
                ),
                (
                    "foreign-output",
                    valid_fake_cargo.replace(
                        first_copy,
                        "    (minimized / 'invented').write_bytes(b'not a seed')\n",
                    ),
                    5,
                    ["cargo afl cmin output is not a distinct subset of its input"],
                ),
                (
                    "mutated-input",
                    valid_fake_cargo.replace(
                        first_copy, first_copy + "    first.write_bytes(b'mutated')\n"
                    ),
                    5,
                    ["cargo afl cmin changed its staged input"],
                ),
            )
            for name, source, timeout, reasons in cases:
                with self.subTest(case=name):
                    fake_cargo.write_text(source, encoding="utf-8")
                    started = time.monotonic()
                    report = run_matrix(
                        root,
                        root / "target" / f"cmin-{name}",
                        targets=["lexer"],
                        fuzz_seconds=1,
                        build_timeout_seconds=5,
                        replay_timeout_seconds=5,
                        fuzz_timeout_slack_seconds=1,
                        cmin_timeout_seconds=timeout,
                        environment=environment,
                    )
                    self.assertLess(time.monotonic() - started, 20)
                    target = report["targets"][0]
                    minimization = target["corpus_minimization"]
                    self.assertEqual(report["status"], "fail")
                    self.assertEqual(target["status"], "fail")
                    self.assertEqual(minimization["status"], "fail")
                    self.assertEqual(
                        [failure["stage"] for failure in report["failures"]],
                        ["target:lexer:cmin"] * len(reasons),
                    )
                    for failure, reason in zip(report["failures"], reasons):
                        self.assertIn(reason, failure["reason"])
                    self.assertIsNone(target["fuzz"])
                    self.assertIsNone(target["afl_stats"])
                    self.assertEqual(minimization["input"]["file_count"], 3)
                    self.assertTrue(report["provenance"]["sources_stable"])
                    self.assertEqual(tracked_corpus_digests(root), tracked_corpus)
                    if name == "nonzero-exit":
                        self.assertEqual(minimization["exit_code"], 5)
                        self.assertFalse(minimization["timed_out"])
                        self.assertTrue(minimization["input_unchanged"])
                        self.assertEqual(minimization["output"]["file_count"], 1)
                        self.assertTrue(minimization["output_subset_of_input"])
                    if name == "timeout":
                        self.assertTrue(minimization["timed_out"])
                        self.assertTrue(
                            minimization["process_group_cleanup_required"]
                        )
                        self.assertFalse(minimization["forced_process_group_cleanup"])
                        self.assertEqual(
                            minimization["termination_signal"], signal.SIGTERM
                        )
                        self.assertIsNone(minimization["output"])
                    if name == "foreign-output":
                        self.assertEqual(minimization["exit_code"], 0)
                        self.assertFalse(minimization["output_subset_of_input"])
                    if name == "mutated-input":
                        self.assertFalse(minimization["input_unchanged"])

    def test_exceptions_retain_a_terminal_report(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "checkout"
            root.mkdir()
            make_repository(root)
            output = root / "target" / "exception"
            with mock.patch.object(
                fuzz_matrix,
                "validate_manifest",
                side_effect=RuntimeError("injected manifest failure"),
            ):
                report = run_matrix(
                    root,
                    output,
                    targets=["lexer"],
                    fuzz_seconds=1,
                    build_timeout_seconds=5,
                    replay_timeout_seconds=5,
                    fuzz_timeout_slack_seconds=1,
                )
            self.assertEqual(report["status"], "fail")
            self.assertEqual(report["failure"]["stage"], "manifest-validation")
            self.assertIn("injected manifest failure", report["failure"]["reason"])
            self.assertTrue(report["provenance"]["sources_stable"])
            retained = json.loads(
                (output / "execution.json").read_text(encoding="utf-8")
            )
            self.assertEqual(retained, report)

            initialization_output = root / "target" / "initialization-exception"
            with mock.patch.object(
                fuzz_matrix,
                "controlled_environment",
                side_effect=RuntimeError("injected initialization failure"),
            ):
                initialization_report = run_matrix(
                    root,
                    initialization_output,
                    targets=["lexer"],
                    fuzz_seconds=1,
                    build_timeout_seconds=5,
                    replay_timeout_seconds=5,
                    fuzz_timeout_slack_seconds=1,
                )
            self.assertEqual(initialization_report["status"], "fail")
            self.assertEqual(
                initialization_report["failure"]["stage"], "initialization"
            )
            self.assertIn(
                "injected initialization failure",
                initialization_report["failure"]["reason"],
            )
            self.assertFalse(initialization_report["provenance"]["sources_stable"])
            self.assertIn("sources_after", initialization_report["provenance"])


if __name__ == "__main__":
    unittest.main()
