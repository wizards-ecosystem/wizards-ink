import hashlib
import json
from pathlib import Path
import subprocess


base = Path(__file__).resolve().parent
checkout = base.parents[1]
source_path = Path('C:/Users/isaac/Documents/wizards-ink/evals/leetcode/problems/lc0155_min_stack.wzi')
source = source_path.read_bytes()
candidate = source[source.index(b'struct Entry'):source.index(b'test "')]
commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=checkout, text=True).strip()
assert commit == '4c6a2140964c5502f8a63ffa424dbc64fd76a3cd'
assert not subprocess.check_output(['git', 'status', '--porcelain'], cwd=checkout, text=True).strip()
rows = []
for count in [1000, 2000, 4000]:
    path = base / f'minstack_{count}.wzi'
    body = f'''fn main() uses io {{
    let count = {count}
    var stack = min_stack()
    for offset in 0..count {{
        let value = count - offset
        stack.push(value)
        assert stack.top() == Some(value)
        assert stack.get_min() == Some(value)
    }}
    assert stack.len() == count
    var checksum = 0
    for value in 1..=count {{
        assert stack.get_min() == Some(value)
        assert stack.top() == Some(value)
        let popped = stack.pop()
        assert popped == Some(value)
        checksum += popped ?? 0
    }}
    assert stack.len() == 0
    assert checksum == count * (count + 1) / 2
    print("{{count}} {{checksum}} {{stack.len()}}")
}}
'''
    generated = b'// Diagnostic micro-workload; no original audit workload is replaced.\n' + candidate + body.encode('utf-8')
    path.write_bytes(generated)
    assert path.read_bytes().split(b'fn main() uses io')[0].endswith(candidate)
    rows.append({'file':path.name,'source_sha256':hashlib.sha256(generated).hexdigest(),'pushes':count,'pops':count,'expected_stdout':f'{count} {count * (count + 1) // 2} 0\n'})
record = {'commit':commit,'source_path':str(source_path),'source_sha256':hashlib.sha256(source).hexdigest(),'copied_candidate_sha256':hashlib.sha256(candidate).hexdigest(),'candidate_preservation':'Exact bytes from struct Entry through the last candidate helper before the first original test.','example_source':'crates/wizc/examples/text_bench.rs','example_sha256':hashlib.sha256((checkout/'crates/wizc/examples/text_bench.rs').read_bytes()).hexdigest(),'workloads':rows,'limits':['Separate diagnostic micro-workloads; original audit assertions and sizes remain unchanged.','Only allocation/retain/COW counts and correctness are interpreted. The concurrent root audit invalidates latency comparisons.','text_bench warms the program, times repeated runs, then resets counters and collects exactly one further execution; retained time fields are not performance claims.']}
(base/'workloads.json').write_text(json.dumps(record,indent=2)+'\n',encoding='utf-8')
print(json.dumps(record))
