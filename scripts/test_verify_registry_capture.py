"""Offline smoke checks at the same command line used with retained evidence."""
import hashlib
import json
import subprocess
import sys
import unittest
from pathlib import Path

CHECKER = Path(__file__).with_name("verify_registry_capture.py")


class CaptureTest(unittest.TestCase):
    def test_cli(self):
        digest = hashlib.sha256(CHECKER.read_bytes()).hexdigest()
        entry = {"name": "wzi", "vers": "0.3.0", "cksum": digest, "yanked": False}
        current = json.dumps(entry)
        other = json.dumps(dict(entry, vers="0.2.0"))
        cases = [
            (200, current, 0),
            (200, other + "\n" + current, 0),
            (200, other, 1),
            (200, json.dumps(dict(entry, yanked=True)), 3),
            (200, json.dumps(dict(entry, cksum="f" * 64)), 3),
            (200, json.dumps(dict(entry, name="wizc")), 2),
            (200, json.dumps(dict(entry, yanked=0)), 2),
            (200, json.dumps(dict(entry, cksum="")), 2),
            (200, json.dumps(dict(entry, vers="0.03.0")), 2),
            (200, current + "\n" + current, 2),
            (200, current[:-1] + ', "yanked": false}', 2),
            (200, current + "\n{", 2),
            (200, current[:-1] + ', "invalid": NaN}', 2),
            (200, "[]", 2),
            (200, "", 2),
            (304, current, 2),
            (404, "", 2),
            (429, current, 2),
            (503, current, 2),
        ]
        for status, body, code in cases:
            with self.subTest(status=status, body=body):
                result = subprocess.run(
                    [sys.executable, str(CHECKER), "wzi", "0.3.0", str(CHECKER), "--status", str(status)],
                    input=body, capture_output=True, text=True, check=False,
                )
                self.assertEqual(result.returncode, code, result.stderr)
                self.assertEqual(bool(result.stdout.strip()), code == 0)
                if code == 0:
                    self.assertIn(digest, result.stdout)


if __name__ == "__main__":
    unittest.main()
