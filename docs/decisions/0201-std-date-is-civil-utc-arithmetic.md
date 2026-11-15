# ADR-0201: `std.date` is civil UTC arithmetic

- Status: accepted
- Date: 2026-11-14
- Extends: [ADR-0028](0028-stdlib-scope.md) (it listed dates in the ordinary-Wizzy ring as `std.time.Date`)
- Extends: [ADR-0200](0200-the-integrator-declares-m2-on-what-a-tier-runs.md) (a clause is met by a corpus program)

## Problem

G-081 requires that "ordinary-library JSON/framing, HTTP, dates and digest/MAC have bounded
conformance". JSON, HTTP and the digests have modules and vectors. Dates have nothing, so the clause
cannot be met. ADR-0028 names `std.time.Date`, but `std.time` is a minting module whose operations carry
the `time` effect, and a date is not a clock reading: converting 1,794,639,909 seconds to a calendar day
needs no authority. A general dates library (zones, locales, durations, formatting patterns) is a large
surface that is stable only in its civil core.

## Program

`std.time` answers `now_ms` and `monotonic_ms` as integers, and nothing converts such a value to a
calendar date or reads one back from text. A program that logs an event, stamps a JSON document or reads
a stored timestamp needs that conversion and RFC 3339 text, which is the format the other standard
modules' consumers exchange. No program in the tree needs a zone, a locale or a duration.

## Decision

**G-081's dates clause is met by `std.date`, a pure UTC civil-date module with RFC 3339 text. Time zones,
locales and durations wait for a program that needs them.**

1. **A separate module, written in Wizzy, with no effect.** It is `import std.date` beside `std.json`,
   `std.crypto` and `std.http`, and it never reads a clock. The clock stays `std.time`, so a program joins
   them as `date.from_unix(time.now_ms() / 1000)`.
2. **Two structs and one enum.** `Date { year, month, day }`, `DateTime { civil, hour, minute, second }`
   and `Error { Shape, OutOfRange(field), Trailing }`.
3. **Proleptic Gregorian, UTC only, whole seconds.** `from_unix` and `to_unix` use days-from-civil
   arithmetic with floor division, so negative seconds and years before 1 convert, and year 0 is a leap
   year. `is_leap`, `days_in_month` and `weekday` (1 Monday to 7 Sunday) answer calendar questions.
4. **RFC 3339 text.** `format` writes `YYYY-MM-DDTHH:MM:SSZ`. `parse` reads `Z` or a numeric offset,
   normalizes to UTC, reads and drops a fraction of a second, and refuses everything else with the typed
   error: a malformed shape, a field out of range (a second of 60 included, since there are no leap
   seconds, and a UTC year outside 0 to 9999), and text after the timestamp.

## Rejected

- **`std.time.Date`.** `std.time` carries the `time` effect, so a pure conversion placed there would
  either carry an effect it does not use or split the module. A separate module keeps the effect row of
  every date function empty.
- **A time-zone database.** It is data that changes several times a year and needs a source of truth the
  language does not have. A program that needs a zone converts with an offset it holds.
- **Locales and pattern formatting (`strftime`).** Text for people varies by locale and is a library
  concern once a program needs one; RFC 3339 is the one format the other standard modules exchange.
- **A `Duration` type.** Subtracting two `to_unix` values already gives seconds as an `Int`, and a second
  numeric type would need its own arithmetic and overflow rules before any program asks.
- **Leap seconds.** A second of 60 is not representable in Unix time, so accepting it would either
  collapse two seconds into one or invent a value `to_unix` cannot return.
- **Keeping the fraction of a second.** `DateTime` is whole seconds so that equality and `to_unix` are
  exact. A program that needs sub-second timestamps holds its own fraction.

## Interactions

- **Memory:** values are three or four `Int` fields. `parse` allocates the list of characters of its
  input and `format` one string.
- **Effects, authority, concurrency:** no function carries an effect or needs a capability, so the
  module is callable from any task and under any manifest. `days_in_month` panics on a month outside 1
  to 12, like an index out of bounds.
- **Overflow:** `to_unix` is `Int` arithmetic, which panics on overflow, so a year near the 64-bit limit
  is refused by the arithmetic and not wrapped.
- **Tooling:** `date` appears in the unknown-module message and the standard source table through
  `MODULES`, with no other list to keep in step. The prelude inventory is generated and gains no rows.
- **Native and component boundaries:** none; the module is ordinary Wizzy on every backend.
- **Self-hosting:** none.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). The module is new and additive; no
existing program changes meaning.

## Acceptance

One corpus program, `crates/wizc/tests/programs/date/std_date_holds_the_civil_calendar_vectors.wzi`,
holds the epoch, 2000-02-29, the non-leap 1900 and 2100, the last second of 1969, year 1, year 0 and a
negative year, round trips over a spread of seconds and the end of every month, the RFC 3339 section 5.8
examples that have no leap second, and one refusal for each error. The clause is met when it passes on
the Linux reference host at the declared revision.

## Rationale

The civil core is the part of dates that does not change: the Gregorian rules and the Unix epoch are fixed,
and RFC 3339 is a profile of ISO 8601 that the HTTP, JSON and log formats the other modules handle already
use. Hinnant's days-from-civil algorithm needs only integer arithmetic, so the module is ordinary Wizzy
that the compiler checks like user code, as ADR-0028 asks of everything outside the minting core. Every
refused feature is additive later and none changes the meaning of what ships, which is why the surface
stops at what a program needs now.

Sources read for this record: [RFC 3339](https://www.rfc-editor.org/rfc/rfc3339) section 5.6 for the
grammar and section 5.8 for the examples, and Howard Hinnant's
[chrono-Compatible Low-Level Date Algorithms](https://howardhinnant.github.io/date_algorithms.html) for
`days_from_civil` and `civil_from_days`.

## Revisit if

- A program needs a time zone, a locale, a duration or a sub-second timestamp: supersede this record with
  the smallest type that program needs.
- `std.time` gains a sub-second clock and a program formats it: add the fraction to `DateTime` and
  `format`.
- A format other than RFC 3339 (HTTP-date) is needed by `std.http` itself.
