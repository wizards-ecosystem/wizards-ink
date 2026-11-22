# Exercism canonical data

Wizzy solutions to 91 exercises from Exercism's
[problem-specifications](https://github.com/exercism/problem-specifications) at commit
`4812c213a2647e2034ad5ac78155ce9265cdd171` (2026-11-16). The repository is MIT-licensed
(Copyright (c) 2014, 2019, 2021 Exercism).

Each `<exercise>.wzi` is a hand-written solution followed by a `main` with one `assert` for each case of
the exercise's `canonical-data.json`. Exercism wrote those expected values for every language track, so
they do not depend on this compiler. A one-off script converted them mechanically and is not kept here.
The newest version of a case replaces any case it reimplements. `main` prints `<exercise>: <n> cases`,
and `<exercise>.stdout` holds that line. The corpus runner runs every program on the VM and on native
code.

Two cases of `reverse-string` are left out. They reverse grapheme clusters, and Wizzy's strings have
no grapheme segmentation ([ADR-0057](../../docs/decisions/0057-strings-count-characters.md)). One
`gigasecond` case is left out because it checks that `add` does not change its argument, which value
semantics guarantees for every call.

Run one from the repository root: `wzi run evals/exercism/luhn.wzi`.
