# Retained gate for the 2026-09-06 declaration

Evidence for the [declaration record](../../milestone-declarations-2026-09-06.md) at
commit `57a1d77403942d6c5146d3875437d13e87941962`, the commit that carries that record. Nothing here is law.

## windows/

`gate.json` is the record of the CI-equivalent runner on the Windows GNU host: one
entry per check with its argv, exit code, seconds, log name and log digest, plus the
toolchain identities, the `Cargo.lock` digest before and after, and the working-tree
status before and after. The run had 26 checks and 0 failed;
`cargo test --locked --no-fail-fast` reported 1960 passed, 0 failed,
3 ignored across 75 result groups. `stack-profile/`
is the complete output of `scripts/stack_profile.py`, the runner CI executes in its test
job, including `execution.json` and the sampled frame-address reports.

## linux/

`linux.json` summarizes the same revision gated in a WSL2 Ubuntu guest on the same
machine from a fresh clone: format, Clippy, the full test suite and
`scripts/stack_profile.py`, with the log digests, the kernel and toolchain identities,
and the test counts. `driver.log` is the shell driver's output, and `stack-profile/`
is the Linux runner output.

## gate_runner.py

The runner that produced `windows/`. It is retained so the command list is exact; it
runs every `ci.yml` job a Windows GNU host can run and records each one whether or not
it passes.

## Scope

Both runs are local. Hosted jobs on this private repository are refused at GitHub's
billing preflight, macOS has never been exercised, and every number comes from one
machine. Coverage, Miri and the nightly soak were not run.
