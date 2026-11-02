"""WZAUDIT: marks the harness tests that read evidence kept at the tag (ADR-0174)."""
import unittest

from evidence import SUITE

PRESENT = (SUITE / "comparisons/arrays/cases.json").is_file() and (SUITE / "results/scope-review-2026-09-05.json").is_file()

needs_retained = unittest.skipUnless(PRESENT, "reads evidence kept at the tag; restore it with: python scripts/restore_evidence.py")
