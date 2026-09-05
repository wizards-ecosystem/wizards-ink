import datetime
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys

base = Path(__file__).resolve().parent
checkout = base.parent.parent
phase = sys.argv[1]
assert phase in ('before', 'after')
reference = Path('C:/Users/isaac/Documents/wizards-ink-foundation-checkpoint2/target/minstack-cost-4c6a214')
inputs = json.loads((reference / 'workloads.json').read_text())
sources = base / 'sources'
sources.mkdir(exist_ok=True)
for row in inputs['workloads']:
    original = reference / row['file']
    assert hashlib.sha256(original.read_bytes()).hexdigest() == row['source_sha256']
    target = sources / row['file']
    if target.exists():
        assert hashlib.sha256(target.read_bytes()).hexdigest() == row['source_sha256']
    else:
        shutil.copyfile(original, target)
(base / 'inputs.json').write_text(json.dumps(inputs, indent=2) + '\n')
if phase == 'before':
    identity = json.loads((base / 'before-build.json').read_text())
    rows = inputs['workloads'][:1]
else:
    gate = json.loads((base / 'gate.json').read_text())
    assert len(gate) == 3 and all(row['exit_code'] == 0 for row in gate)
    hashes = json.loads((base / 'source-hashes.json').read_text())
    for path, expected in hashes.items():
        assert hashlib.sha256((checkout / path).read_bytes()).hexdigest() == expected
    command = ['cargo', '+1.97.1', 'build', '-p', 'wizc', '--example', 'text_bench', '--locked']
    with (base / 'after-build.stdout').open('wb') as out, (base / 'after-build.stderr').open('wb') as err:
        code = subprocess.run(command, cwd=checkout, stdout=out, stderr=err).returncode
    assert code == 0, code
    binary = base / 'text_bench_after.exe'
    shutil.copyfile(checkout / 'target/debug/examples/text_bench.exe', binary)
    identity = dict(command=command, cwd=str(checkout), exit_code=code,
        base_commit=subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=checkout, text=True).strip(),
        source_hashes=hashes, binary=str(binary), binary_sha256=hashlib.sha256(binary.read_bytes()).hexdigest())
    (base / 'after-build.json').write_text(json.dumps(identity, indent=2) + '\n')
    rows = inputs['workloads']
binary = Path(identity['binary'])
assert hashlib.sha256(binary.read_bytes()).hexdigest() == identity['binary_sha256']
results = []
for row in rows:
    source = sources / row['file']
    for backend in ('tree', 'vm'):
        command = [str(binary), str(source), backend]
        started = datetime.datetime.now(datetime.UTC).isoformat()
        run = subprocess.run(command, cwd=checkout, capture_output=True, timeout=120)
        stem = f"{phase}_{source.stem}_{backend}"
        (base / f'{stem}.stdout').write_bytes(run.stdout)
        (base / f'{stem}.stderr').write_bytes(run.stderr)
        assert run.returncode == 0, (command, run.stderr)
        report = json.loads(run.stdout)
        assert report['output'] == row['expected_stdout']
        record = dict(row, phase=phase, command=command, cwd=str(checkout), backend=backend,
            started_at_utc=started, finished_at_utc=datetime.datetime.now(datetime.UTC).isoformat(),
            timeout_seconds=120, exit_code=run.returncode, correct_output=True,
            binary_sha256=identity['binary_sha256'], report=report,
            stdout_file=f'{stem}.stdout', stdout_sha256=hashlib.sha256(run.stdout).hexdigest(),
            stderr_file=f'{stem}.stderr', stderr_sha256=hashlib.sha256(run.stderr).hexdigest())
        results.append(record)
        (base / f'{phase}-runs.json').write_text(json.dumps(results, indent=2) + '\n')
        print(json.dumps(record), flush=True)
