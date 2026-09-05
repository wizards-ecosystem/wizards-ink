import datetime
import hashlib
import json
from pathlib import Path
import re
import subprocess

base = Path(__file__).resolve().parent
checkout = base.parent.parent
commands = [
    ('fmt', ['cargo', '+1.97.1', 'fmt', '--all']),
    ('clippy', ['cargo', '+1.97.1', 'clippy', '--all-targets', '--', '-D', 'warnings']),
    ('test', ['cargo', '+1.97.1', 'test', '--locked']),
]
results = []
for name, command in commands:
    print(json.dumps({'starting': name, 'command': command}), flush=True)
    started = datetime.datetime.now(datetime.UTC).isoformat()
    with (base / f'{name}.stdout').open('wb') as out, (base / f'{name}.stderr').open('wb') as err:
        code = subprocess.run(command, cwd=checkout, stdout=out, stderr=err).returncode
    record = dict(name=name, command=command, cwd=str(checkout), exit_code=code,
        started_at_utc=started, finished_at_utc=datetime.datetime.now(datetime.UTC).isoformat())
    if name == 'test':
        output = (base / 'test.stdout').read_text()
        summaries = re.findall(r'test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored;', output)
        record['summaries'] = len(summaries)
        record['passed'] = sum(int(row[1]) for row in summaries)
        record['failed'] = sum(int(row[2]) for row in summaries)
        record['ignored'] = sum(int(row[3]) for row in summaries)
    results.append(record)
    (base / 'gate.json').write_text(json.dumps(results, indent=2) + '\n')
    print(json.dumps(record), flush=True)
    if code:
        raise SystemExit(code)
changed = subprocess.check_output(['git', 'diff', '--name-only'], cwd=checkout, text=True).splitlines()
added = subprocess.check_output(['git', 'ls-files', '--others', '--exclude-standard'], cwd=checkout, text=True).splitlines()
(base / 'source-hashes.json').write_text(json.dumps({path: hashlib.sha256((checkout / path).read_bytes()).hexdigest() for path in sorted(set(changed + added))}, indent=2) + '\n')
