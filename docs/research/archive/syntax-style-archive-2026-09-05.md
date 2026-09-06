# Syntax study archive, 2026-09-05

> **Archived 2026-09-06.** A preserved historical study, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

The former root `SYNTAX_STYLE.wzi` was an early language sketch, first committed on
2026-08-25 and last edited on 2026-08-31. Its statement that the compiler predates
ADRs 0043–0064 became stale, and several examples no longer used accepted spellings.
The interrupted audit recorded this as
[WZA-007](../../../evals/leetcode/findings/WZA-007-syntax-style-file-does-not-compile.md).

The original file is preserved byte for byte as
[syntax-style-2026-08-31.wzi](../artifacts/syntax-style-2026-08-31.wzi). Its header and
programs describe that historical study; they are neither current guidance nor an
acceptance fixture. Keeping the original distinguishes design evidence from a silently
rewritten account of what the language once looked like.

Current syntax is defined by the [specification](../../spec/README.md) and demonstrated
by the gated [v0.1 acceptance corpus](../../../examples/v0.1/). The
[algorithm audit](../../../evals/leetcode/README.md) carries the continuing LeetCode work,
including source-bound reviews and measured status. Its author claims are not a
substitute for current verification. New teaching material must draw from executable
fixtures and pass their gate, as required by G-008 and G-110.
