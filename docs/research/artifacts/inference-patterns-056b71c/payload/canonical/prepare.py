import hashlib
import json
import subprocess
from pathlib import Path

output = Path(__file__).resolve().parent
legacy = output.parent
base = "4304c3d8e593e76b7ab1c9238d0c062f1ed5cba8"
cases = json.loads((legacy / "inputs.json").read_bytes())
population = json.loads((legacy / "population.json").read_bytes())
for case in cases:
    for module in case["modules"]:
        source_path = module.pop("path")
        source = module["source"].encode("utf-8")
        assert hashlib.sha256(source).hexdigest() == module["sha256"]
        assert subprocess.check_output(["git", "show", f"{base}:{source_path}"]) == source
        module["sourcePath"] = source_path
        module["logical_path"] = module["name"] + ".wzi"
population["logicalFilenamePolicy"] = "Each standalone module is main.wzi; graph modules use their declared logical module name plus .wzi. sourcePath records the committed fixture provenance independently. Exact fixture source bytes and 951+5 case order are unchanged."
population["legacyInputsSha256"] = hashlib.sha256((legacy / "inputs.json").read_bytes()).hexdigest()
for name, value in (("inputs.json", cases), ("population.json", population)):
    (output / name).write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8", newline="\n")
print(json.dumps({name: hashlib.sha256((output/name).read_bytes()).hexdigest() for name in ("inputs.json", "population.json")}), flush=True)
