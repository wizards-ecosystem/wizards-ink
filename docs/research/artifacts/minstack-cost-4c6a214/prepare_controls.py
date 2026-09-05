import hashlib
import json
from pathlib import Path

base = Path(__file__).resolve().parent
original = json.loads((base / 'workloads.json').read_text())
controls = dict(original, workloads=[])
old = b'fn last<T: Copy>(xs: List<T>) -> T?'
new = b'fn last(xs: List<Entry>) -> Entry?'
controls['candidate_preservation'] = 'Deliberate diagnostic control: only generic last signature specializes T:Copy to concrete Entry. Candidate body, all other helpers, main workload and every assertion are unchanged from matched baseline.'
controls['control_change'] = dict(original=old.decode(), control=new.decode())
for row in original['workloads'][:2]:
    source = (base / row['file']).read_bytes()
    assert hashlib.sha256(source).hexdigest() == row['source_sha256']
    assert source.count(old) == 1
    source = source.replace(old, new)
    name = row['file'].replace('.wzi', '_concrete.wzi')
    (base / name).write_bytes(source)
    controls['workloads'].append(dict(row, file=name,
        source_sha256=hashlib.sha256(source).hexdigest(),
        baseline_source=row['file'], baseline_sha256=row['source_sha256']))
(base / 'controls.json').write_text(json.dumps(controls, indent=2) + '\n')
