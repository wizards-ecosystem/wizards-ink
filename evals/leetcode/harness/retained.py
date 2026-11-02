"""WZAUDIT: marks the harness tests that read evidence kept at the tag (ADR-0174)."""
import unittest

from evidence import SUITE

RESTORE = "git restore --source=evidence-2026-11 -- ':(glob)evals/leetcode/results/**/*.json' ':(glob)evals/leetcode/comparisons/*/*.json'"

needs_retained = unittest.skipUnless(
    (SUITE / "comparisons/arrays/cases.json").is_file() and (SUITE / "results/scope-review-2026-09-05.json").is_file(),
    f"reads evidence kept at the tag; restore it with: {RESTORE}",
)
