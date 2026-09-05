import re
import unittest
from pathlib import Path


WORKFLOW = Path(__file__).resolve().parents[1] / ".github/workflows/release.yml"


def jobs(source):
    return dict(re.findall(r"^  ([a-z][a-z0-9-]*):\n(.*?)(?=^  [a-z][a-z0-9-]*:|\Z)",
                           source.split("\njobs:\n", 1)[1], re.MULTILINE | re.DOTALL))


def prerequisites(body):
    match = re.search(r"^    needs:\s*(\[[^]]*\]|[a-z][a-z0-9-]*)", body, re.MULTILINE)
    return set(re.findall(r"[a-z][a-z0-9-]*", match[1])) if match else set()


class AgentRehearsalWorkflowTests(unittest.TestCase):
    def setUp(self):
        self.source = WORKFLOW.read_text(encoding="utf-8")
        self.jobs = jobs(self.source)

    def test_every_publication_and_attestation_waits_for_rehearsal(self):
        for name in ("build", "build-site", "publish", "crates-io", "deploy-production"):
            with self.subTest(job=name):
                self.assertIn("agent-rehearsal", prerequisites(self.jobs[name]))
                conditions = re.findall(r"^    if: (.*)$", self.jobs[name], re.MULTILINE)
                self.assertFalse(any("always()" in condition for condition in conditions))
        attesting_jobs = {name for name, body in self.jobs.items() if "uses: actions/attest@" in body}
        self.assertEqual(attesting_jobs, {"publish"})
        for name in attesting_jobs:
            self.assertRegex(self.jobs[name], r"if: github.event_name == 'push' && github.event.repository.private == false\n        uses: actions/attest@")
        self.assertIn("if: github.event_name == 'push'", self.jobs["publish"])
        for name in ("crates-io", "deploy-production"):
            self.assertIn("    if: github.event_name == 'push' && github.event.repository.private == false", self.jobs[name])
        for name in ("build", "build-site"):
            self.assertNotIn("attestations: write", self.jobs[name])
            self.assertNotIn("id-token: write", self.jobs[name])
            self.assertNotIn("artifact-metadata: write", self.jobs[name])

    def test_complete_comparison_precedes_every_attestation_and_publication(self):
        body = self.jobs["publish"]
        compare = body.index("name: compare the complete archive set before public attestation")
        capture = body.index("name: capture the exact archives and workflow provenance")
        attest = body.index("uses: actions/attest@")
        publish = body.index("name: publish the pushed tag")
        self.assertLess(compare, capture)
        self.assertLess(capture, attest)
        self.assertLess(attest, publish)
        self.assertNotIn("--subset", body)
        self.assertIn("subject-path: dist/*", body)
        self.assertIn("--provenance candidate-build.json", body)
        self.assertIn("path: |\n            dist/*\n            candidate-build.json", body)
        for name in ("build", "build-site", "publish"):
            self.assertIn("name: agent-rehearsal-identity", self.jobs[name])
            self.assertIn("--summary rehearsal/agent-rehearsal-summary.json", self.jobs[name])
            self.assertIn('if [ "$ALLOW_UNVERIFIED_ARCHIVES" = true ]; then', self.jobs[name])
        self.assertIn("ALLOW_UNVERIFIED_ARCHIVES: ${{ github.event_name != 'push' || github.event.repository.private }}", self.source)
        for name in ("build", "build-site"):
            self.assertIn("--subset", self.jobs[name])

    def test_failed_or_skipped_rehearsal_blocks_all_public_descendants(self):
        blocked = {"agent-rehearsal"}
        while True:
            next_blocked = blocked | {name for name, body in self.jobs.items() if prerequisites(body) & blocked}
            if next_blocked == blocked:
                break
            blocked = next_blocked
        self.assertTrue({"build", "build-site", "publish", "crates-io", "deploy-preview", "deploy-production"} <= blocked)

    def test_manual_build_only_path_does_not_skip_the_dependency_job(self):
        gate = self.jobs["agent-rehearsal"]
        self.assertIsNone(re.search(r"^    if:", gate, re.MULTILINE))
        self.assertIn("REQUIRE_EVIDENCE: ${{ github.event_name == 'push' && github.event.repository.private == false }}", gate)
        self.assertIn('if [ "$REQUIRE_EVIDENCE" = true ]; then\n            arguments+=(--required)', gate)
        self.assertIn("if: github.event_name == 'workflow_dispatch'", self.jobs["publish"])
        self.assertIn("github.event_name == 'push' && vars.WIZZY_AGENT_EVIDENCE_COMMIT || inputs.evidence_commit", self.jobs["metadata"])

    def test_source_cases_and_frozen_release_inputs_remain_trusted(self):
        gate = self.jobs["agent-rehearsal"]
        self.assertIn("EVIDENCE_COMMIT: ${{ needs.metadata.outputs.evidence-commit }}", gate)
        self.assertIn("LANGUAGE_LEVEL: ${{ needs.metadata.outputs.language-level }}", gate)
        self.assertIn("PREVIOUS_LANGUAGE_LEVEL: ${{ needs.metadata.outputs.previous-language-level }}", gate)
        self.assertNotIn("--cases", gate)
        self.assertNotIn("ref:", gate)
        self.assertIn("WIZZY_LANGUAGE_LEVEL: ${{ needs.metadata.outputs.language-level }}", self.jobs["build-site"])
        self.assertIn("WIZZY_PREVIOUS_LANGUAGE_LEVEL: ${{ needs.metadata.outputs.previous-language-level }}", self.jobs["build-site"])
        self.assertIn("path: agent-rehearsal-summary.json", gate)
        self.assertIn('cat agent-rehearsal-summary.json', gate)

    def test_metadata_and_publication_share_the_validated_semver_identity(self):
        metadata = self.jobs["metadata"]
        self.assertIn('prerelease=$(python scripts/release_version.py', metadata)
        self.assertIn('--tag "$REQUESTED_TAG" --version "$version"', metadata)
        self.assertIn('echo "prerelease=$prerelease"', metadata)
        self.assertIn('cargo metadata --no-deps --format-version 1', metadata)
        self.assertNotIn('"$REQUESTED_TAG" =~', metadata)
        publish = self.jobs["publish"]
        self.assertIn('RELEASE_PRERELEASE: ${{ needs.metadata.outputs.prerelease }}', publish)
        self.assertIn('if [ "$RELEASE_PRERELEASE" = true ]; then', publish)
        self.assertNotIn('*-*)', publish)

    def test_worker_aliases_fit_the_actual_worker_dns_label(self):
        wrangler = WORKFLOW.parents[2] / "site/wrangler.jsonc"
        worker = re.search(r'"name":\s*"([^"]+)"', wrangler.read_text(encoding="utf-8"))[1]
        source = "0123456789abcdef" * 2 + "01234567"
        for job, prefix in (("deploy-preview", "preview-"), ("deploy-production", "release-")):
            with self.subTest(job=job):
                template = re.search(r"--preview-alias=(.+)", self.jobs[job])[1]
                alias = template.replace("${{ needs.metadata.outputs.commit }}", source)
                self.assertEqual(alias, prefix + source)
                self.assertRegex(alias, r"^[a-z][a-z0-9-]*$")
                self.assertLessEqual(len(f"{alias}-{worker}"), 63)

    def test_production_artifact_recheck_uses_the_available_node_runtime(self):
        production = self.jobs["deploy-production"]
        setup = production.index("uses: actions/setup-node@")
        check = production.index("name: recheck the downloaded publication artifact")
        upload = production.index("name: upload the checked publication artifact")
        self.assertLess(setup, check)
        self.assertLess(check, upload)
        self.assertIn("working-directory: site\n        run: node scripts/check-machine-docs.mjs", production[check:upload])
        self.assertNotIn("pnpm", production[check:upload])


if __name__ == "__main__":
    unittest.main()
