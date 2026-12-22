"""Check which replay receipts `verify.py fixed-point` accepts from another machine."""

import json
from pathlib import Path
import sys
import tempfile

import verify

COMPONENT = "libwizbin_component.a"


def receipt(machine, musl, **artifacts):
    return {
        "kind": "wizzy-seed-replay-v3", "source": {}, "rust": {}, "vendor_sha256": "", "hops": [], "run": None,
        "musl": {"version": musl}, "machine": {"id_sha256": machine, "system": "Linux"},
        "artifacts": {"B": "b", COMPONENT: "c", **artifacts},
    }


def main():
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary)
        out = root / "evidence"
        if verify.main(["fixed-point", "--out", str(out), "--replay", str(root / "missing.json")]) != 2 or out.exists():
            return "a missing receipt was not refused before the first job"
        (root / "seed").mkdir()
        (root / "seed" / "replay.json").write_text(json.dumps(receipt("here", "gcc 15")), encoding="utf-8")
        result, why = verify.clean_replay(receipt("there", "gcc 13", **{COMPONENT: "other"}), root)
        if result != "pass" or not all(part in why for part in (COMPONENT, "gcc 13", "gcc 15")):
            return f"a receipt that differs only in the component archive: {result}: {why}"
        result, why = verify.clean_replay(receipt("there", "gcc 13", B="other", **{COMPONENT: "other"}), root)
        if result != "fail" or "differ in B, " not in why:
            return f"a receipt that differs in B: {result}: {why}"
    return None


if __name__ == "__main__":
    sys.exit(main())
