# ADR-0226: The language's tables have one source that both compilers read

- Status: accepted
- Date: 2026-11-28
- Amends: [ADR-0220](0220-the-wizzy-compiler-is-a-package-measured-against-stage-0-by-dump.md) in where
  the Wizzy compiler takes the built-in declarations from; [ADR-0225](0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md)
  in what the two-frontend differential compares (the readings of one source, not two copies of it)
- Amended 2026-12-06: the data file is `crates/wizir/src/language.toml`, in the crate with no
  dependencies, so every crate that needs a fact can embed it
- Amended 2026-12-07: the toolchain release and the levels it reads reach the Wizzy compiler from
  the toolchain that launches it (decision 6), and `[toolchain]` is not a table; a `[[type]]` row
  may say `prelude`; the other data tables of decision 3 are deferred, and `[effects]` then lands
- Amended 2026-12-21: no package loads as `not-yet`; a level without switches is refused (decision 6)

## Problem

The facts that define the language without being written by any program are kept by hand in several
places: the built-in functions and their signatures, the host modules and their types, the
compiler-owned types and the items the compiler finds by name, the built-in conversions, the scalars and
containers, the reserved words, the standard effect forest, the foreign-clause vocabularies, and the
language level. Stage 0 restates them inside itself (`check/world/builtins.rs` keeps the built-in type
names twice, `check/world/bootstrap.rs` lists the prelude's built-in names beside the signature tables
and drops a misspelled one in silence, and four fact tables per built-in sit apart from the signatures),
and the Wizzy compiler restates them again in `compiler/src/*.wzi`. Nothing makes the copies agree, and
they have not: the Wizzy compiler's second copy of the effect forest lacked `ambient` and `proc`. The
Wizzy compiler's body stage needs the largest table, the built-in function list, and must not write a
third copy of it.

## Decision

1. **One checked-in source.** Each fact is written once: the prelude in `crates/wizc/src/`, the data
   in `crates/wizir/src/language.toml`. Stage 0 embeds the files (`include_str!`, as it does the prelude) and the Wizzy compiler reads them
   from the standard directory it is already given. Nothing checks that copies agree, because no copy
   is left.
2. **A declaration is said in Wizzy.** Whatever the language can declare is declared in Wizzy text
   that both compilers already parse. The prelude's interfaces are in `prelude.wzi`. The compiler-owned
   enums and structs (`Option`, `Result`, `Desc`, `ParseError`, `FaultKind`, `Range`, `Utf8Error`,
   `Denial`, `Enforcer`, ...) and each host module's types (`fs`, `env`, `io`, `time`, `random`,
   `bytes`, `num`, `process`, `secrets`, `net`) are `[[type]]` rows of `language.toml`: `declaration`
   holds the Wizzy declaration with its fields and variants, which each compiler reads with its own
   module parser; `module` names the host module (absent for a compiler-owned type); `docs` is its doc
   text; `keeps` lists the traits it keeps outside its module and `affine` says it moves though it is
   no resource, the facts the declaration cannot express. A row's place in the file is the type's
   position in images. The language adds no form and changes none.
3. **Everything else is data, in one file**, `crates/wizir/src/language.toml`, in the part of TOML
   both compilers' readers accept (headers, `[[array]]` tables, strings, booleans, arrays, inline
   tables; no numbers). Types inside it are written as Wizzy type text and read by each compiler's own
   type parser; an effect is its dotted path. Its tables:
   - `[[function]]`: every built-in function, one row per overload: `name`; `module` (absent for the
     prelude); `generics`, each a Wizzy generic parameter (`T`, `resource T`, `T: Ord`) with the
     meaning it has in a written function; `params`, each a type with its passing (`inout List<T>`,
     `read Map<K, V>`, `T`); `result`; `uses`, the effects a call performs; `behavior`, the facets
     beyond effects (`state`, `suspend`, `nondeterministic`, `terminate`, `nonportable`);
     `cleanup` and `normal-cleanup`, the parameters a call takes ownership of on every exit and on
     normal exit; `allocates`; `wrapper-only` for the primitives only generated wrappers may call; and
     `implementation`, the key of the engine operation that runs it, written as the operation's words
     (`list-new`, `convert Int128`, `integer wrapping add`, `bytes-number read Int32 big`,
     `cap open-dir write`). A row's `cleanup` names its type parameters. A family of rows that a rule
     would generate (the conversions between numeric types, the integer operations of each overflow
     family, the byte-order readers and writers) is written out row by row: a rule is logic, and each
     compiler would carry its own.
   - `[[scalar]]` and `[[container]]`: each built-in scalar with its other spellings (`Int64` is `Int`,
     `Byte` is `Uint8`), and each container with its parameters and their bounds. `Never` is a
     scalar row.
   - `[[type]]`: the compiler-owned and host types of decision 2.
   - `[lang]`: the items the compiler gives a meaning to, each named once (`ConvertsTo`, `Iterator`,
     `Json`, `Stride`, `Restart`, the range reversal, the test root and its `Caps` parameter, each
     resource's built-in close). Each compiler resolves every entry once at start and refuses a name
     that does not resolve; nothing else finds an item by its spelling.
   - `[effects]`: the standard effect forest, each effect with the target grammar a grant of it
     takes (`fs.read:/tmp`, `net.connect:host:443`, none).
   - `[foreign]`: the closed vocabularies of the foreign-boundary clauses (`abi`, `trust`, `affinity`,
     `twin`, `reentrancy`, the header words) and the shape classes.
   - `[words]`: the reserved words, which lex as one kind and are refused where they are parsed, and
     the level switches that change a word (`cell` at the rehearsal level).
   - `[toolchain]`: the language level this toolchain reads.
4. **Facts, never logic.** The source holds what is true of the language. How a compiler lexes,
   parses, lowers and checks stays its own: a grammar keyword is part of each parser's grammar and is
   compared by the lex and parse differential, not listed as data; the engine operation behind an
   `implementation` key is stage 0's, and the Wizzy compiler reads the key without giving it meaning
   until it runs programs. The two compilers stay independent implementations measured against each
   other by dump (ADR-0220, ADR-0225).
5. **Stage 0 reads the source once per process.** On first use it indexes the embedded files, each row by
   its name, module and place, without reading a type; a row is read into its immutable record the
   first time it is used, once per process for every thread, and what needs every row asks for all of
   them. Its type texts are read by stage 0's own parser, with the rule a function reads each with,
   and turned into types directly, so reading needs no compiler operation. The reading is charged to a
   meter of its own, never to the check that triggers it: a check's usage is the same whether or not an
   earlier check in the process read the rows it needs, so a resource limit is reached the same way in a
   long-lived process. That meter counts, so the cost is reported, and sets no limit, since the work is
   bounded by the size of the embedded source, the toolchain's own text and not user input. No build
   script reads the files, since one would need a third TOML reader and a third type parser. A source
   that does not
   read, or a row that names an unknown type, effect or implementation key, is a defect of the
   toolchain and stops it with the row named; it is never skipped. The Wizzy compiler reads the files
   from disk, so for it they are input: an unreadable or malformed source is a diagnostic naming the
   file and the row. Only stage 0's embedded copy failing is a toolchain defect.
6. **The toolchain release is the workspace version.** It is written once, in the workspace
   `Cargo.toml`, which both compilers read: stage 0 through Cargo, the Wizzy compiler with its own TOML
   reader.
7. **What derives and what stops restating.** The prelude inventory
   ([spec/prelude-inventory.md](../spec/prelude-inventory.md)), `wzi` symbol listings and the agent
   reference derive from the compilers' readings of the source. Docs that list a table (the spec's
   reserved words and scalar types, the site's syntax grammar) cite the source or are generated from it.
   Tests and `crates/wizcore` restate no table; the oracle's own semantics of a built-in stay its own,
   for the same reason the two compilers stay apart. Docs never fail a build.

## Rejected

- **Stage 0 writes its tables out and a check keeps the file current.** Two sources and a check between
  them, which is the defect itself.
- **A built-in declared as a Wizzy function without a body.** The language has no such form outside an
  interface, and the owner's syntax review kept the syntax as it is. A built-in is a data row whose
  signature is written in Wizzy type text.
- **Generating Rust tables at build time.** It needs a TOML reader and a type parser in the build
  script beside the ones stage 0 already has.
- **Rules for generated families.** Each compiler would implement the rule; a written row is a fact.

## Interactions

- Audit fix unit U6 (findings 10, 11, 12, 13, 15, 19) is this decision applied to stage 0: one record
  per built-in replaces the four fact tables and the prelude name list, the type-name tables derive from
  `[[scalar]]`, `[[container]]` and the declarations, compiler-owned ids follow declaration order, and
  every lang item resolves through `[lang]`.
- Audit fix unit U7 (finding 14): the authority checker's target forms and the audit's exercised effects
  derive from `[effects]` and each row's `uses`.

## Acceptance

- No table named in the problem is written in more than one place in the repository.
- Every corpus program's verdict and diagnostics are unchanged, except where a copy was wrong; each such
  change is listed with its cause in the change that makes it.
- For `wzi check` of a one-line program, stage 0's own work-unit meter and its allocation count,
  before and after, are reported as numbers; the one-time read costs no more than a few percent of
  either.
- The ignored frontend, outline and declaration sweeps pass.

## Rationale

Two compilers that each restate the language agree only as far as someone kept them in step. When both
read one source, a disagreement between them is a disagreement in reading, which is what the
differential exists to find. Keeping the source to declarations and plain rows keeps it readable by a
person and by both compilers' existing readers, and keeps the language's definition in one place.

## Revisit if

- The language gains a form that declares a function without a body; the `[[function]]` rows then
  become Wizzy declarations.
- The one-time read costs stage 0 measurable start-up work; a cheaper encoding of the same rows is
  then chosen, still read by stage 0's own readers.
- The Wizzy compiler is installed apart from the repository, where no workspace `Cargo.toml` exists to
  read the toolchain release from.
- Tooling needs a source location for a host type's declaration, or type ids stop being positional;
  the `[[type]]` rows then become one Wizzy file per host module.

**Amended 2026-12-06 (decisions 2 and 3).** The compiler-owned and host types were first to be one
`host/<module>.wzi` file per host module, with a `[[sealed]]` table for what a declaration cannot say.
They are `[[type]]` rows instead. The runtime and images know these types by position, and their order
interleaves modules, so reading them file by file would renumber them and every image seed; the row
order is the position. `keeps` and `affine` on the row replace `[[sealed]]`, which was never written.

**Amended 2026-12-07 (decisions 3 and 6).** The Wizzy compiler cannot read the workspace `Cargo.toml`:
an installed compiler has none, and neither TOML reader accepts its integers and multi-line arrays. The
release also cannot be a `[toolchain]` row, since Cargo needs the workspace version and the row would be
its second copy, and the levels a toolchain reads depend on how stage 0 was built (the test-only
`rehearsal-level` feature adds one). So the facts stay where stage 0 has them, the workspace version
(`TOOLCHAIN`) and `Level::SUPPORTED`, and the toolchain that launches the Wizzy compiler hands both
over as arguments of a project mode: the release as named, and the levels it reads, the current one
first. The Wizzy compiler keeps no copy. A package at a level it reads but whose switches it does not
implement yet loads as `not-yet`. This holds while stage 0 launches the Wizzy compiler; once the Wizzy
compiler is built on its own, the release it names is its own package manifest's version.

**Amended 2026-12-07 (decisions 2 and 3).** Both compilers build the compiler-owned and host types
from the `[[type]]` rows alone, in row order: a row without `module` is named bare in every module,
and a row with `module` belongs to that host module unless it says `prelude = true`, as `Secret` does,
which every module names bare while `std.secrets` still owns it for sealing. The other tables of
decision 3, `[[scalar]]`, `[[container]]`, `[lang]`, `[effects]`, `[foreign]` and `[words]`, are
deferred, and both compilers keep them as code until each lands whole: stage 0 in `wizir::language`
(`STD_EFFECTS`), `check/world/builtins.rs` (the reserved and prelude type names, which also list the
scalars and containers), `check/world/type_lowering.rs`, `foreign/contract.rs` and
`wizir::prelude` (the host module names); the Wizzy compiler in `world.wzi` and `foreign.wzi`. Each
table is the input of a stage 0 subsystem (the authority checker's grant targets, type lowering, the
foreign contract checker, the lexer's level switches), so landing one means moving that subsystem onto
the rows, which is audit units U6 and U7, not a change to the Wizzy compiler alone; reading only part
of a table would leave its other half restated. Until then a disagreement in those tables shows up
only through the dump comparison.

**Amended 2026-12-07 (decision 3).** `[effects]` lands in both compilers: one key per standard
effect, its dotted path quoted where it has a dot, in the order a world declares them, and as its
value an inline table. `target` is the form a grant's target takes: `none`, `path`, `executable`,
`host` (a host and an optional port), `host-and-port` or `variables` (names separated by commas).
`full-authority = true` says holding the effect is holding every authority (`process`), so a manifest
says so instead of listing it as a peer. A grant on a namespace (`fs:`, `net:`) takes a target that
some effect beneath it takes. Stage 0's forest, the built-ins' `uses`, the authority checker's target
forms and its full-authority test read it; the Wizzy compiler builds its forest from it.

**Amended 2026-12-07 (decision 3).** `[[scalar]]` and `[[container]]` land in both compilers. A
scalar row has `name` and the other `spellings` it is written by; `Never` is one, and since a program
names no `Never` (only an expression that never completes has it), each compiler binds that row to its
never type and lowers no written `Never`, as before. A container row has `name` and `params`, each
read as a written type parameter for its bound alone: a container holds any value, so a parameter
without a bound needs no `Copy`, and it has one bound at most. Which traits a scalar or container
lacks, or has whatever its arguments (`Float` has no `Hash`, a `Channel` is always `Copy`), stays each
compiler's trait logic, as stage 0's solver decides it from the type.

**Amended 2026-12-07 (decision 3).** Two more tables land in both compilers. `[modules]` names the
host modules, one key per module in the order `std` lists them, each an inline table for the facts a
module carries beyond its name (none yet); `std` is the root an import names, not a row, and a module's
place is its id. `[foreign]` holds the whole foreign vocabulary as lists of words: `header` (the
clauses a binding's header takes), `function` (the clauses a binding function takes one each of),
`abi`, `trust`, `affinity`, `returns` and `reentrancy`. Stage 0's parser reads `function` too. The shape
classes are facts about scalars, so a `[[scalar]]` row says `foreign = "integer"` or `"float"` for
the class it crosses a native binding as, and has no `foreign` where it cannot cross. A spelling
crosses as its scalar does, so `Byte` now crosses as `Uint8` does: the hand lists that refused it
disagreed with the row that makes `Byte` and `Uint8` one type.


**Amended 2026-12-07 (decisions 1 and 5): the WIR-M instruction table.** ADR-0228 item 4's one
table of instructions is `crates/wizir/src/instructions.toml`, a file of its own because it is the
image format's (ADR-0214), not the language's. One `[[instruction]]` row per instruction, and a
row's place is its opcode, as a `[[type]]` row's place is its position. `name` is the variant;
`operands` lists each operand in encoding order as `name: kind`, the kind its meaning (`reg`,
`reg?`, `int`, `float`, `bool`, `count`, `target`, `variant`, `string`, `number`, `spec`, `path`,
`captures`, `writebacks`, `plan`, `decomposition`, `fn`, `builtin`, `struct`, `enum`, `const`,
`body`, `root`, `place`, `operand`, `callee`, `numeric`, `class`); `effects` lists what the
instruction does to registers in order, each either `operand: access [need]` on a `reg`, `reg?`,
`place` or `root` operand (`read`, `inspect`, `take`, `update`, `drop`, `write`, `clobber`; a need
of `int`, `float`, `bool` or `boxed` after `read`, `take` or `update`) or `derivation(operands)`
where the effect depends on another operand's value or a program table (a place's path, a run of
registers, a cleanup plan, captures, a call's window). A derivation is logic, so each compiler
implements it under its name: stage 0 has one `Effects` method per derivation. `result` states the
type the instruction writes in a closed vocabulary the file's header lists: `none`, a fixed
representation, or a rule on named operands of the kinds it reads (`domain`, `operand`, `store`,
`variant`, `tuple`, `returns`), as WebAssembly states each instruction's result type in its typing
rule and Cranelift's meta language ties a result to an operand's type. `docs` is optional.
Stage 0 reads this file in a build script, the one exception to decision 5: it includes the crate's
own line reader (`#[path]`), needs no type parser, and generates `Op`, the codec's instruction
list, `Op::effects` and `Op::result_rule`, so no opcode, operand order, plain effect or result rule
is written in Rust. The Wizzy compiler reads it with `compiler/src/instructions.wzi`, which returns
each operand's `instructions.Kind` and each row's `instructions.ResultRule`.
Prior art: LLVM's TableGen and Cranelift's `cranelift-codegen-meta` generate instruction enums and
codecs from one description at build time; WebAssembly's single opcode table serves every tool.

**Amended 2026-12-21 (decisions 3 and 6).** The 2026-12-07 sentence that a package at a level the Wizzy
compiler reads but has no switches for loads as `not-yet` is withdrawn: no such verdict exists. The
Wizzy compiler now takes the release and the levels from `toolchain.toml` in the installed toolchain.
It has the switches of `2026` and of the test-only `rehearsal` level, and refuses a toolchain file that
lists any other level, before it reads a package. A package that names a level the file does not list is
refused as `unsupported-level`, naming the levels the toolchain reads, as stage 0 refuses it.
