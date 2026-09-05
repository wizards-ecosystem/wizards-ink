import datetime
import hashlib
import json
from pathlib import Path
import subprocess

base = Path(__file__).resolve().parent
checkout = base.parent.parent
metadata = json.loads((base / 'workloads.json').read_text())
build = json.loads((base / 'build.json').read_text())
runs = json.loads((base / 'runs.json').read_text())
controls = json.loads((base / 'control-runs.json').read_text())
phase = json.loads((base / 'phase-runs.json').read_text())
assert len(runs) == 6 and len(controls) == 4 and len(phase) == 2
assert all(row['exit_code'] == 0 and row['correct_output'] and not row['timed_out'] for row in runs + controls + phase)

def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def evidence(row):
    count = row['pushes']
    counter = row['report']['counters']
    if row in runs:
        expected = 5 * count * count + 80 * count + 8 if row['backend'] == 'vm' else (11 * count * count + 179 * count) // 2 + 16
        assert counter['retains'] == expected
    return {key: row[key] for key in ('file', 'source_sha256', 'backend', 'pushes', 'pops', 'exit_code', 'correct_output')} | {'counters': counter}

differences = []
for row in controls:
    baseline = next(old for old in runs if old['pushes'] == row['pushes'] and old['backend'] == row['backend'])
    delta = baseline['report']['counters']['retains'] - row['report']['counters']['retains']
    count = row['pushes']
    assert delta == 5 * count * count + 3 * count
    differences.append(dict(pushes=count, backend=row['backend'], retains_removed=delta, exact_formula='5*N*N + 3*N'))

source_paths = [
    'crates/wizc/examples/text_bench.rs',
    'crates/wizc/src/check/world.rs',
    'crates/wizc/src/check/traits.rs',
    'crates/wizc/src/check/mod.rs',
    'crates/wizc/src/check/infer.rs',
    'crates/wizc/src/interp/eval/machine.rs',
    'crates/wizc/src/interp/eval.rs',
    'crates/wizc/src/interp/builtins.rs',
    'crates/wizc/src/interp/value.rs',
    'crates/wizc/src/interp/heap.rs',
    'crates/wizc/src/vm/compile.rs',
    'crates/wizc/src/vm/compile/expr.rs',
    'crates/wizc/src/vm/compile/calls.rs',
    'crates/wizc/src/vm/exec.rs',
    'docs/decisions/0010-memory-optimized-rc.md',
    'docs/decisions/0082-linearity-is-structural.md',
]
status = subprocess.check_output(['git', 'status', '--porcelain'], cwd=checkout, text=True)
head = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=checkout, text=True).strip()
assert head == metadata['commit'] and status == ''
assert sha(Path(metadata['source_path'])) == metadata['source_sha256']
assert sha(Path(build['binary'])) == build['binary_sha256']

report = {
    'schema_version': 1,
    'tag': 'WZAUDIT',
    'kind': 'diagnostic-micro-workload-counter-investigation',
    'created_at_utc': datetime.datetime.now(datetime.UTC).isoformat(),
    'compiler_revision': head,
    'compiler_binary_sha256': build['binary_sha256'],
    'profile': build['profile'],
    'platform': 'x86_64-pc-windows-gnu',
    'toolchain': build['rustc'],
    'build_command': build['command'],
    'root_audit_source': {'path': metadata['source_path'], 'sha256': metadata['source_sha256'], 'unchanged_after_investigation': True},
    'checkpoint_source_clean_after': status == '',
    'source_files_edited': [],
    'source_hashes': {path: sha(checkout / path) for path in source_paths},
    'baseline': [evidence(row) for row in runs],
    'concrete_signature_controls': [evidence(row) for row in controls],
    'generic_control_retain_differences': differences,
    'fill_only_controls': [evidence(row) for row in phase],
    'baseline_formulas_observed_at_three_sizes': {
        'vm_retains': '5*N*N + 80*N + 8',
        'tree_retains': '(11*N*N + 179*N)/2 + 16',
        'vm_allocations': '18*N + 4',
        'tree_allocations': '19*N + 5',
        'vm_cow_clones': '0',
        'tree_cow_clones': 'N',
        'limit': 'Exact fits for retained runs plus source-derived counting relation; not latency estimates or a universal runtime formula.'
    },
    'findings': [
        {
            'id': 'MINSTACK-COST-1',
            'summary': 'Copy bounds are lost when generic builtin arguments receive resource-retention masks, causing full list cleanup scans in last<T:Copy>.',
            'evidence_status': 'Confirmed by signature-only control, exact counter delta, and shared source path.',
            'source_chain': [
                'check/world.rs:132 ResourceShapes::of propagates Ty::Param into formula.params at153; List<T> preserves it at154; holds_resource at1083 compares only with empty formula and accepts no bounds.',
                'check/traits.rs:68 Data implies Copy; bound closure is at77. FnInfo.bounds is already closed owner context. infer.rs:3151/3165 uses self.param_bounds when finalizing linear_exprs/linear_pats.',
                'interp/eval/machine.rs:1822 builtin_retain instantiates builtin formal types with call_type_args, then calls holds_resource with no enclosing Copy bounds. Generic last body retains residual Ty::Param(0).',
                'vm/compile.rs:721 body slot resource masks and vm/compile/expr.rs:7 expression masks likewise use holds_resource without enclosing bounds. compile.rs:377 propagates masks through Dup/Load. vm/exec.rs:3090 retained_call_args consumes these masks.',
                'interp/builtins.rs:397 ListLen and514 ListGet read their arguments without popping them. BuiltinArgs::retained at95 returns the marked list as owned cleanup input.',
                'interp/eval/machine.rs:1560 start_owned_values and vm/exec.rs:3160 finish_delivery invoke cleanup_values. interp/value.rs:504 cleanup_plan walks List values and push_children at564 clones every Entry; Heap::clone at850 records each retain.'
            ],
            'cost_derivation': 'ForN pushes andN pops, last is called once inside each push at sizes0..N-1, twice after each push at1..N, and twice before each pop atN..1. Sum of observed list sizes=(5*N*N+3*N)/2. Each last performs len andget, each causing one cleanup scan. One retained Entry per element per scan yields exactly5*N*N+3*N extra retains. Every concrete-control pair removes exactly this value on both backends, without changing allocations or COW counts.',
            'actual_resource_distinction': 'An unconstrained T may instantiate to a resource. A value-consuming generic length operation must close resource-bearing arguments after the builtin borrows their representation. Nominal resources and resource-containing mixtures remain possible even if unrelated type parameters are Copy. T:Copy, including closed Data bounds, excludes resource payloads by ADR0082. Bounds-sensitive classification must retain genuine cleanup; skipping cleanup solely because an operation reads a list would be wrong.',
            'minimal_repair_options': [
                'Preferred semantic owner repair: evaluate the existing ResourceFormula against the checked lexical generic bounds. Formula.always stays true; only formula.params proven Copy may be eliminated. Preserve the existing conservative no-context query for callers with no proof. Feed this one predicate to both interpreter builtin masks and VM resource metadata.',
                'Carry the checked owner context through body metadata, including inherited closure bounds and any separately compiled body/default context, rather than looking up a generic callee bound using caller parameter indices. At4c BodyInfo retains slots/types/cells but not bounds; infer::pop_body is a natural point to retain closed bounds or already-finalized resource facts.',
                'Equivalent alternative: finalize resource presence facts per expression and slot during inference, where param_bounds already exists, then consume those shared facts in both backends. Existing linear_exprs/linear_pats contain Copy-aware evidence, but a partial expression-only substitution is insufficient because VM Load/Dup/Project can overwrite masks from slot state. Keep one complete ownership classification mechanism.'
            ]
        },
        {
            'id': 'MINSTACK-COST-2',
            'summary': 'The tree evaluator retains its inout-place validation read while immediately dispatching zero-argument List.pop, making an otherwise unique list shared.',
            'evidence_status': 'Source-confirmed temporary lifetime with phase/counter evidence; no compiler patch or patched before/after run has been made.',
            'source_chain': [
                'interp/eval/machine.rs:741 ReceiverPlace matches self.read_place(&place) and calls next_arg inside Ok(_). ArgPlace at748 has the same lifetime shape.',
                'interp/eval.rs:744 place_read clones the root and field projection; s.entries therefore yields another List heap handle.',
                'With no explicit arguments, next_arg at1869 immediately enters next_param at1887, which takes the place and calls dispatch_resolved without returning an Action::Eval boundary. ListPop atinterp/builtins.rs:386 therefore executes inside the validation match arm.',
                'The successful read Value remains in the Rust match scrutinee until after the arm expression finishes. WzList::pop atinterp/value.rs:215 calls Heap::make_mut atinterp/heap.rs:775, which clones the shared Vec and all Entry handles.',
                'For ListPush, explicit Entry argument evaluation returns Action::Eval before mutation, so the validation temporary is dropped first. The fill-only phase measures zero COW clones on both backends; adding drain gives exactlyN clones in tree only. The concrete signature control leaves this effect intact.'
            ],
            'primary_language_reference': 'https://doc.rust-lang.org/reference/destructors.html#temporary-scopes',
            'cost_derivation': 'Copies occur at drain lengthsN,N-1,...,1: N list clones andN*(N+1)/2 cloned Entry handles. This explains the remaining quadratic component of the concrete tree control; other retain overhead stays linear.',
            'minimal_repair': 'End the successful validation read at a statement boundary before advancing argument/parameter dispatch, or explicitly consume its Value with drop before next_arg. Preserve validation error order and ownership transfer. Apply the same lifetime rule to ReceiverPlace and ArgPlace. This only releases the temporary representation handle; it must not invoke guest resource cleanup or drop the actual caller-owned place.'
        }
    ],
    'positive_regression_design': [
        'Small lawfulN64/128/256 generic List<Entry> stack fixture on tree andVM, compared with concrete helper, verifies identical output and linear allocation/retain growth with zero COW for unique push/pop. Count relationships, not wall-clock thresholds.',
        'Generic T:Copy and T:Data callers, nested closure using inherited bounds, and a wrapper containingT ensure lexical owner facts reach builtin argument masks and VM load/project propagation.',
        'Generic unconstrained T instantiated with a declared resource, using a legal consuming length/discard path, verifies every resource closes exactly once in reverse list order. Include nested resource containers and mixtures of Copy parameters plus a fixed resource field so formula.always cannot be cleared.',
        'Existing resource cancellation/panic/cleanup-order suites remain required. Add focused success and ordinary guest-error ownership delivery cases proving marked arguments remain protected and cleanup proceeds with the same primary/suppressed behavior.',
        'An intentional List alias must preserve snapshot value semantics and still trigger COW on mutation. Pair with unaliased zero-argument pop and a final explicit inout argument case to guard both validation continuation arms. Bounds/argument evaluation order must remain unchanged.'
    ],
    'limitations': [
        'No compiler/library source was changed; the repairs are proposals awaiting root authorization.',
        'This is an isolated dev-profile build at4c6a214, not the root release binary or a result for the full LeetCode155 tests.',
        'Original audit inputs and assertions remain unchanged. Controls are separately labeled diagnostic programs; concrete last is not an audit candidate substitution.',
        'All12 diagnostic runs pass, but none grants current suite pass credit or extends the audit denominator.',
        'text_bench warms, executes its timing loop, then resets counters and captures one execution. Raw timing fields are retained but not interpreted because root workloads may contend for CPU; no latency or final complexity performance claim is made.',
        'Genuine resource regression fixtures are proposed and source-reviewed here, not executed during this diagnostic-only task.',
        'The original oversized100000-element author stress may add other costs. These ordinary inputs establish two concrete runtime costs; they do not prove either is the sole cause of every original timeout.'
    ],
}
(base / 'report.json').write_text(json.dumps(report, indent=2) + '\n')
artifacts = {path.name: sha(path) for path in sorted(base.iterdir()) if path.is_file() and path.name != 'artifact-hashes.json'}
(base / 'artifact-hashes.json').write_text(json.dumps(artifacts, indent=2) + '\n')
print(json.dumps({'report': str(base / 'report.json'), 'sha256': sha(base / 'report.json'), 'runs_passed': len(runs) + len(controls) + len(phase), 'source_clean': status == ''}))
