<!-- WZAUDIT: seventeen text comparison contracts; not language law. -->

# Comparing the seventeen text algorithms

This family compares existing Wizzy solutions with concrete Python, Go and Rust
implementations under their original problem constraints. Its complete required
inventory has passed on the VM, independent tree walker and three reference languages;
[scorecards](scorecards.md) retain source-bound costs and independent source judgments.
The catalog denominator remains 150. These entries do not establish
76 completed solutions, full native performance, human predictability or M1 signoff.

The selected IDs are 3, 5, 17, 20, 22, 43, 49, 72, 76, 91, 97, 125, 139, 150,
424, 567 and 1143. [contract.json](contract.json) binds all original sources, 27
functions, two RPN enums, historical reviews and manifest dispositions. The 68
drivers add transport and observation scaffolding; they do not edit the original
problem files. [cases.json](cases.json) declares maximum and boundary inputs and
consumes the fixed small-domain enumerations in the independent oracle.

## Counted scalar transport

Each input line is a parameter followed by a string count, then a scalar count and
that many integer scalar values for each string. Every field is consumed. Zero-length
strings are explicit. Whitespace inside a string is a scalar value, not a delimiter.
LC22 uses parameter `n` and no strings; LC424 uses parameter `k` and one string.
The other parameters are zero. LC139 carries the text followed by its dictionary
words; LC150 carries its token vector.

Wire integers use canonical decimal spelling: `0` or a nonzero digit followed by
digits, with an optional minus sign for negative values. Every driver refuses plus
signs, leading zeros and negative zero in wire fields. Decoded RPN operands are
string content and retain their separate spelling rules.

A scalar is an integer from 0 through `0x10FFFF`, excluding `0xD800..0xDFFF`.
Wizzy reconstructs strings at runtime with `character()` and `join()`. This follows
[String law](../../../../docs/spec/08-strings.md): `chars()` and `len()` count scalar
values, whereas `byte_count()` counts UTF-8 bytes. The wire never injects input text
into program source.

LC3 has no silent ASCII restriction. Its original statement names English letters,
digits, symbols and spaces without defining an ASCII range. Non-ASCII symbols and
spaces are covered; broader Unicode fixtures remain labeled extensions. `e` followed
by U+0301 represents one extended grapheme and two distinct scalars, so its LC3 answer
is 2. There is no normalization, UTF-16 indexing or grapheme segmentation. The other
16 tasks retain their specified ASCII alphabets and original length bounds.

Every output line starts with `R`. Scalar answers contain one integer; Boolean
answers are exactly `0` or `1`. A string answer carries a scalar count and values;
string lists carry a string count and counted strings. Anagram groups carry a group
count and a counted string list per group. Validators inspect every scalar and every
occurrence. Hashes and output lengths do not substitute for complete answers.

## Original domains and output relations

| Task | Required maximum and relation |
| --- | --- |
| LC3 | 100,000 characters; exact longest distinct-scalar window length. Broader all-distinct scalar maxima are separate extensions |
| LC5 | 1,000 English letters/digits; any maximum palindromic source substring |
| LC17 | Current primary input has 1 to 4 digits from 2 to 9; all 256 words at `7777` or `9999`. Historical empty input remains an extension |
| LC20 | 10,000 bracket characters, including deep, crossed and unfinished stacks |
| LC22 | Every `n` from 1 through 8; all 1,430 balanced length-16 strings at 8 |
| LC43 | Two 200-digit canonical decimal strings; complete product, without BigInteger or whole-operand numeric conversion in any solver |
| LC49 | 10,000 words of up to 100 lowercase letters; complete anagram partition with duplicate occurrences preserved |
| LC72 | Two strings of up to 500 lowercase letters, including empty sides; exact minimum edit distance |
| LC76 | Both strings up to 100,000 English letters; unique minimum answer content, or empty when absent |
| LC91 | 100 decimal digits; only the final answer is promised to fit signed 32 bits |
| LC97 | Source lengths up to 100 each and target up to 200; exact interleaving Boolean, including empty and wrong-length cases |
| LC125 | 200,000 printable ASCII characters; ignore non-alphanumeric characters and ASCII case |
| LC139 | Text up to 300; up to 1,000 distinct dictionary words of up to 20 letters, reusable without limit |
| LC150 | Valid RPN with operands −200 through 200 and signed-32 intermediates; 9,999 is the largest valid odd token count under the 10,000 cap |
| LC424 | 100,000 uppercase letters and budget from zero through length; exact maximum replacement window length |
| LC567 | Both lowercase sources up to 10,000; contiguous permutation membership |
| LC1143 | Both lowercase sources up to 1,000; exact LCS length |

LC5 ties, LC17/22 order and LC49 group/member order follow the original output
relations. LC76 uniqueness concerns string content: two minimum intervals may contain
the same answer. LC91 admits dead-prefix/suffix inputs whose irrelevant decoding
counts exceed machine integers. Its preserved solver counts only prefix-reachable
suffixes; references keep that guarantee. Admission uses an independent arbitrary-
precision oracle and imposes no invented intermediate-count promise.

RPN admission constrains operand values without inventing canonical decimal token
spelling. Signed and leading-zero representations compatible with `parse_int()` are
retained as representation controls, separately from the statement's examples. Token
bytes are charged when describing parsing cost; a bounded integer value does not
bound the length of its string representation. The Python reference strips leading
zeros before its numeric conversion, so its digit-conversion limit does not reject
compatible bounded-value tokens. No process-wide parser setting is changed.

LC76 linear time and LC97 one-row additional memory are separately labeled statement
follow-ups, targeted by the preserved algorithms. Materialized character views,
dictionary keys, output buffers and ownership work remain charged separately. Existing
historical failures and extensions are retained rather than relabeled as primary passes.

## Evidence populations

Required correctness covers every selected case on Wizzy VM/tree and all three
reference languages. Small-domain expectations use interval enumeration, codebook
cuts, expression trees, edit graphs, ownership masks, Catalan recurrence and independent
tables. Maximum promises and complete outputs are checked independently. A required
timeout, panic, missing output or invalid receipt leaves the run incomplete.

Go drivers check result and allocation-row writes and fail on delivery errors.
The solver, result framing and counter interval stay unchanged. The retained
[scorecards](scorecards.json) own the original driver source hashes, wrapper sizes,
allocation values and process samples. Those records describe their measured
drivers; checking writes does not turn them into measurements of a corrected binary.
Solver size and readability judgments remain bound to the unchanged solver code.

Across all three comparison families, the separate Windows output-delivery
qualification passed 42 builds, 252 boundary checks and 86 complete Go populations.
In the tested closed-pipe cases, historical drivers exited successfully while
checked drivers failed with the observed Windows panic/exit 2. The closed-stderr
diagnostic is deliberately unobserved: its attribution uses the exact successful
twin, source order and captured empty stdout. The populations retain the original
input order and labels, with the LC347 maximum-cardinality supplement counted
separately. New typed allocation rows and whole-process observations keep their
own source and binary identities; they do not replace the retained scorecards
or establish a quiet timing ranking.

Required observations cover VM and reference populations with one warmup and repeated
process samples. References bracket actual solver calls after decoded input
construction; Rust uses the single shared allocation helper. Python tracked bytes,
Go runtime counters and Rust allocator events are different populations. They cannot
be subtracted or ranked as one memory metric.

Guest counters cover the whole wrapper: file input, scalar decoding, construction,
solver, formatting and teardown. The unchanged standalone observer prepares the
session, WIR and optional native program, then constructs each VM before resetting
counters. `call_named_fn` enters the already compiled program. Its raw phases
`fresh-process` and `after-one-prior-wrapper` are two executions on the same process
thread with fresh VM instances; neither proves an empty starting pool or fresh-thread
state. The separate native-iteration fixture probe uses `run_main_on(None)` and
compiles WIR inside its reset interval. Observer process time includes preparation,
frontend work, optional JIT compilation and both guest executions. These counter
intervals and whole-process populations remain distinct.

Native has exactly 18 fixed diagnostic inputs: one small primary example per task and
the LC3 two-scalar grapheme boundary. A refusal or failure is retained as native
nonqualification. This bounded set does not fulfill full-domain native cost or
asymptotic acceptance. The prior narrow read-iteration repair provides no broader
guarantee here. Existing arrays keep their required full native population; numeric
sequences keep their separately bounded diagnostics.

All results bind the exact source, compiler graph, tools, commands, binary and input
bytes. Process samples may be contended; they supply no quiet-host claim or universal
language ranking. Independent agent readability judgments remain separate from a
human study and owner acceptance.
