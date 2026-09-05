import hashlib
import json
from pathlib import Path

base = Path(__file__).resolve().parent
original = json.loads((base / 'workloads.json').read_text())
source = (base / 'minstack_1000.wzi').read_bytes()
candidate, old_main = source.split(b'fn main() uses io {', 1)
main = b'''fn main() uses io {
    let count = 1000
    var stack = min_stack()
    var checksum = 0
    for offset in 0..count {
        let value = count - offset
        stack.push(value)
        assert stack.top() == Some(value)
        assert stack.get_min() == Some(value)
        checksum += value
    }
    assert stack.len() == count
    assert checksum == count * (count + 1) / 2
    print("{count} {checksum} {stack.len()}")
}
'''
source = candidate + main
name = 'minstack_1000_fill_only.wzi'
(base / name).write_bytes(source)
manifest = dict(original, workloads=[dict(file=name, source_sha256=hashlib.sha256(source).hexdigest(),
    pushes=1000, pops=0, expected_stdout='1000 500500 1000\n')])
manifest['candidate_preservation'] = 'All candidate functions copied exactly. Separate fill-only phase control, preserving push-loop top/min checks; does not replace or shorten the original six fill/drain runs or audit tests.'
(base / 'phase.json').write_text(json.dumps(manifest, indent=2) + '\n')
