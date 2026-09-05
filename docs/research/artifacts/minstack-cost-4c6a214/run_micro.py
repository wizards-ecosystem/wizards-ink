import datetime
import hashlib
import json
import pathlib
import subprocess
import sys

base = pathlib.Path(__file__).resolve().parent
workloads = json.loads((base / (sys.argv[1] if len(sys.argv) > 1 else 'workloads.json')).read_text())
results_file = sys.argv[2] if len(sys.argv) > 2 else 'runs.json'
build = json.loads((base / 'build.json').read_text())
binary = pathlib.Path(build['binary'])
assert hashlib.sha256(binary.read_bytes()).hexdigest() == build['binary_sha256']
results = []
for workload in workloads['workloads']:
    source = base / workload['file']
    assert hashlib.sha256(source.read_bytes()).hexdigest() == workload['source_sha256']
    for backend in ('tree', 'vm'):
        stem = f"{source.stem}_{backend}"
        command = [str(binary), str(source), backend]
        record = dict(workload, backend=backend, command=command,
                      cwd=str(base.parent.parent),
                      compiler_revision=workloads['commit'],
                      compiler_binary_sha256=build['binary_sha256'],
                      profile=build['profile'], timeout_seconds=120,
                      started_at_utc=datetime.datetime.now(datetime.UTC).isoformat())
        try:
            run = subprocess.run(command, cwd=record['cwd'], capture_output=True,
                                 timeout=120)
            stdout, stderr = run.stdout, run.stderr
            record['exit_code'] = run.returncode
            record['timed_out'] = False
        except subprocess.TimeoutExpired as error:
            stdout, stderr = error.stdout or b'', error.stderr or b''
            record['exit_code'] = None
            record['timed_out'] = True
        (base / f'{stem}.stdout').write_bytes(stdout)
        (base / f'{stem}.stderr').write_bytes(stderr)
        record['stdout_sha256'] = hashlib.sha256(stdout).hexdigest()
        record['stderr_sha256'] = hashlib.sha256(stderr).hexdigest()
        record['finished_at_utc'] = datetime.datetime.now(datetime.UTC).isoformat()
        record['stdout_file'] = f'{stem}.stdout'
        record['stderr_file'] = f'{stem}.stderr'
        if record['exit_code'] == 0:
            report = json.loads(stdout)
            assert report['program'] == str(source)
            assert report['implementation'] == {'tree': 'tree-walker', 'vm': 'bytecode-vm'}[backend]
            record['correct_output'] = report['output'] == workload['expected_stdout']
            record['report'] = report
        else:
            record['correct_output'] = False
        results.append(record)
        (base / results_file).write_text(json.dumps(results, indent=2) + '\n')
        print(json.dumps(record), flush=True)
