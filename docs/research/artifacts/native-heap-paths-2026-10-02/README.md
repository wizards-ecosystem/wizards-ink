# Native heap paths: retained runs

The runs behind [the native heap paths record](../../native-heap-paths-2026-10-02.md), made on
the WSL2 Linux runner on 2026-10-04 by `scripts/nightly.py`, the nightly tier's own commands,
which `scripts/test_nightly.py` holds to the scheduled `miri` and `asan` jobs of
`.github/workflows/ci.yml`: the `miri` job at `bea738b` and the `asan` job's two steps at
`c5c49eb`. `manifest.json` binds each file here to its SHA-256, the commit and the exact argument
vectors, and records the toolchain, the host and the wall clock of each run.

| File | What it is |
| --- | --- |
| `unsafe-coverage.txt` | The output of `scripts/miri_scope.py --check` over the native coverage report of the scoped set: every gated `unsafe` block, reached or not, and the JIT-only blocks under their own heading |
| `miri-native.log` | The scoped set under Miri, the native tier's tests included, with the leak check on |
| `asan-native.log` | The `interp::` and `native::` library tests under AddressSanitizer, with the standard library built under the same instrumentation and the leak check on: the `interp::` step with the sanitizer's defaults, then the `native::` step with the fake stack off, each under a line that gives its argument vector |

The two nightly manifests, the `miri` job's other logs (the filter listing, the coverage
build, `miri setup` and the `wizrt` run), the earlier AddressSanitizer run at `bea738b` and the
fake stack control of `56d6f05` are kept with the round's task records outside the repository;
`manifest.json` names the nightly manifests, the earlier run's log and the control's logs by
their SHA-256.
