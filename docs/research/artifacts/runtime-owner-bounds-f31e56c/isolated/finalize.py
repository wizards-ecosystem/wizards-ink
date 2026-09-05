import datetime
import hashlib
import json
from pathlib import Path
import subprocess

base = Path(__file__).resolve().parent
checkout = base.parent.parent
sha = lambda data: hashlib.sha256(data).hexdigest()
hashes = json.loads((base / 'source-hashes.json').read_text())
normalized = {}
for path, expected in hashes.items():
    data = (checkout / path).read_bytes()
    assert sha(data) == expected
    normalized[path] = sha(data.replace(b'\r\n', b'\n'))
(base / 'source-hashes-normalized.json').write_text(json.dumps(normalized, indent=2) + '\n')
gate = json.loads((base / 'gate.json').read_text())
assert len(gate) == 3 and all(row['exit_code'] == 0 for row in gate)
before = json.loads((base / 'before-runs.json').read_text())
after = json.loads((base / 'after-runs.json').read_text())
assert len(before) == 2 and len(after) == 6
assert all(row['exit_code'] == 0 and row['correct_output'] for row in before + after)
for row in after:
    count = row['pushes']
    counters = row['report']['counters']
    assert counters['retains'] == (86 * count + 16 if row['backend'] == 'tree' else 77 * count + 8)
    assert counters['allocations'] == 18 * count + (5 if row['backend'] == 'tree' else 4)
    assert counters['cow_clones'] == 0
    assert counters['live'] == 0
    assert counters['logical_frees'] == counters['allocations']
comparisons = []
for old in before:
    new = next(row for row in after if row['pushes'] == old['pushes'] and row['backend'] == old['backend'])
    comparisons.append(dict(backend=old['backend'], pushes=old['pushes'], pops=old['pops'], source_sha256=old['source_sha256'],
        before=old['report']['counters'], after=new['report']['counters']))
summary = dict(
    schema_version=1,
    task='bounds-aware runtime resource ownership and inout validation lifetime',
    created_at_utc=datetime.datetime.now(datetime.UTC).isoformat(),
    base_commit=subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=checkout, text=True).strip(),
    branch=subprocess.check_output(['git', 'branch', '--show-current'], cwd=checkout, text=True).strip(),
    uncommitted=True,
    source_frozen_after_gate=True,
    source_hashes=hashes,
    source_hashes_lf_normalized=normalized,
    gate=gate,
    baseline_build=json.loads((base / 'before-build.json').read_text()),
    patched_build=json.loads((base / 'after-build.json').read_text()),
    counter_comparisons=comparisons,
    after_counts=[dict(backend=row['backend'], pushes=row['pushes'], pops=row['pops'], source_sha256=row['source_sha256'], counters=row['report']['counters']) for row in after],
    observed_retain_relations={'tree': '86*N + 16', 'vm': '77*N + 8', 'tested_N': [1000, 2000, 4000]},
    new_tests=[
        'check::world::tests::resource_shapes_use_copy_bounds_without_erasing_fixed_resources',
        'ownership::unique_stack_operations_keep_linear_heap_traffic',
        'ownership::closures_inherit_copy_and_data_bounds_for_resource_masks',
        'ownership::an_intentional_alias_still_copies_without_changing_its_snapshot',
        'ownership::compiled_defaults_use_the_callee_generic_owner',
        'generic_builtin_masks_preserve_unconstrained_and_fixed_resource_leaves',
    ],
    initial_gate='First gate stopped on canonical formatting of a new Wizzy fixture after 686 passes; retained under first-gate/. Only the five new fixtures were passed to the formatter, four changed. The complete required gate was rerun and passed.',
    limits=[
        'The original LC155 audit file was not rerun, changed, reduced or replaced. Its retained timeout status is unchanged until root integration and original-file verification.',
        'Counter programs are separate diagnostics and confer no LeetCode suite pass credit.',
        'Dev-profile Windows GNU binary. Timing fields are retained for provenance only and support no latency claim.',
        'Source remains based on0cd0e95; later exclusivity commit is not rebased or included. Root integration will require its combined gate.',
        'Root static review found no blocker; source is frozen for a second independent review. No commit has been created.'
    ])
(base / 'summary.json').write_text(json.dumps(summary, indent=2) + '\n')
manifest = {}
for path in sorted(base.rglob('*')):
    if path.is_file() and path.name != 'artifact-hashes.json':
        manifest[path.relative_to(base).as_posix()] = sha(path.read_bytes())
(base / 'artifact-hashes.json').write_text(json.dumps(manifest, indent=2) + '\n')
print(json.dumps({'summary_sha256': sha((base / 'summary.json').read_bytes()), 'source_files': len(hashes), 'source_hashes_sha256': sha((base / 'source-hashes.json').read_bytes()), 'normalized_hashes_sha256': sha((base / 'source-hashes-normalized.json').read_bytes()), 'gate_sha256': sha((base / 'gate.json').read_bytes())}))
