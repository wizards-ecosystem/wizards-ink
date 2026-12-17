from pathlib import Path
import os
import runpy
import subprocess
import sys
import tempfile
import unittest
from zipfile import ZipFile

SCRIPT = Path(__file__).with_name("package-website-skill.py")
BUILD = runpy.run_path(str(SCRIPT))
BLOB, NAME, ROOT, SOURCES = [BUILD[key] for key in ("BLOB", "NAME", "ROOT", "SOURCES")]


class WebsiteSkillTest(unittest.TestCase):
    def test_website_zip_is_portable_and_reproducible(self):
        root = Path(os.environ.get("WIZZY_SKILL_TEST_ROOT", ROOT)).resolve()
        with tempfile.TemporaryDirectory() as temp:
            outputs = [Path(temp) / name for name in ("one.zip", "two.zip")]
            for archive in outputs:
                subprocess.run(
                    [sys.executable, "-B", str(SCRIPT), "--root", str(root), "--output", str(archive)],
                    check=True,
                )
            self.assertEqual(outputs[0].read_bytes(), outputs[1].read_bytes())
            with ZipFile(outputs[0]) as bundle:
                actual = [item.filename for item in bundle.infolist() if not item.is_dir()]
                self.assertEqual(actual, sorted(f"{NAME}/{path}" for path in SOURCES))
                self.assertIsNone(bundle.testzip())
                for path, source in SOURCES.items():
                    if path != "references/language.md":
                        self.assertEqual(bundle.read(f"{NAME}/{path}"), (root / source).read_bytes())
                language = bundle.read(f"{NAME}/references/language.md").decode()
                self.assertNotIn(BLOB, language)
                self.assertIn("](examples/idioms.wzi)", language)


if __name__ == "__main__":
    unittest.main()
