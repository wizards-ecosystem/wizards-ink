import hashlib
import json
from pathlib import Path
import shutil
import subprocess

base = Path(__file__).resolve().parent
checkout = base.parent.parent
assert subprocess.check_output(['git', 'status', '--porcelain'], cwd=checkout, text=True) == ''
commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=checkout, text=True).strip()
command = ['cargo', '+1.97.1', 'build', '-p', 'wizc', '--example', 'text_bench', '--locked']
with (base / 'before-build.stdout').open('wb') as out, (base / 'before-build.stderr').open('wb') as err:
    code = subprocess.run(command, cwd=checkout, stdout=out, stderr=err).returncode
assert code == 0, code
binary = checkout / 'target/debug/examples/text_bench.exe'
kept = base / 'text_bench_before.exe'
shutil.copyfile(binary, kept)
record = dict(commit=commit, command=command, cwd=str(checkout), exit_code=code,
    binary=str(kept), binary_sha256=hashlib.sha256(kept.read_bytes()).hexdigest(),
    rustc=subprocess.check_output(['rustc', '+1.97.1', '-vV'], cwd=checkout, text=True))
(base / 'before-build.json').write_text(json.dumps(record, indent=2) + '\n')
print(json.dumps(record), flush=True)
