//! Native binding declarations nobody wrote: their clauses in every order, the launch their wrappers derive,
//! and every one-token mutation of them.

#![allow(
    dead_code,
    reason = "each test binary that includes this module uses a different part of it"
)]

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};

use wizc::ast::Item;
use wizc::diagnostics::Severity;
use wizc::level::Level;
use wizc::project::{self, ModuleData};
use wizc::syntax::dump;
use wizc::{syntax, vm};
use wizexec::authority::{Allowance, Launch};
use wizir::span::Span;

use super::generated::{Choices, Recorded, Replayed, Rng, SEEDS, per_seed};
use super::shrink;

pub(super) const SAMPLE_CASES: usize = 2;
pub(super) const SAMPLE_MUTATIONS: usize = 12;

const ERROR: &str = "pub enum BindError {\n    Failed(Int64)\n}\n\npub fn from_code(code: Int64) -> BindError {\n    BindError.Failed(code)\n}\n";

/// Words a mutation writes in place of a token: every clause word, and the punctuation and types around them.
const VOCABULARY: &[&str] = &[
    "abi",
    "trust",
    "affinity",
    "twin",
    "error",
    "resource",
    "cleanup",
    "transfer",
    "yes",
    "no",
    "none",
    "c",
    "trusted",
    "opaque",
    "native",
    "any",
    "loader",
    "symbol",
    "returns",
    "value",
    "handle",
    "status",
    "nullable",
    "size",
    "callbacks",
    "reentrancy",
    "via",
    "abort",
    "fn",
    "uses",
    "io",
    "read",
    "inout",
    "Int",
    "Int32",
    "Float",
    "String",
    "Bytes",
    "BindError",
    "\"x\"",
    "->",
    "-",
    "(",
    ")",
    ",",
    ":",
    "{",
    "}",
    "1",
    "\n",
    "_",
];

/// The parameter types a generated function takes; the first four are what `main` passes a literal for.
const PARAMS: &[(&str, &str)] = &[
    ("Int", "1"),
    ("Int32", "2"),
    ("Float", "1.5"),
    ("read String", "\"text\""),
    ("Uint8", "3"),
    ("Bool", "true"),
    ("read Bytes", ""),
    ("inout Bytes", ""),
];

/// What a generated function returns: its return type, its `returns` word, and whether `main` may call it.
const RETURNS: &[(&str, &str, bool)] = &[
    ("", "value", true),
    (" -> Int", "value", true),
    (" -> Int32", "value", true),
    (" -> Float", "value", true),
    (" -> Result<(), BindError>", "status", true),
    (" -> Result<Int, BindError>", "size-or-error", true),
    (" -> {resource}", "handle", false),
    (" -> Option<{resource}>", "nullable-handle", false),
];

fn shuffled<T>(rng: &mut impl Choices, mut items: Vec<T>) -> Vec<T> {
    for at in (1..items.len()).rev() {
        items.swap(at, rng.below(at + 1));
    }
    items
}

/// A generated module: the error enum, the bindings, a helper `main` calls, one nothing calls, and `main`; with
/// the bindings `main` reaches.
struct Generated {
    source: String,
    reached: BTreeSet<String>,
    resources: usize,
}

fn generate(rng: &mut impl Choices) -> Generated {
    let mut source = ERROR.to_string();
    let (mut main, mut helper, mut idle) = (String::new(), String::new(), String::new());
    let mut reached = BTreeSet::new();
    let mut resources = 0;
    for binding in 0..=rng.below(3) {
        let name = format!("b{binding}");
        let owned: Vec<String> = (0..rng.below(3))
            .map(|at| format!("Handle{binding}{at}"))
            .collect();
        resources += owned.len();
        let mut header: Vec<String> = vec![
            "abi c".to_string(),
            format!(
                "trust {}",
                ["trusted-native", "opaque-native"][rng.below(2)]
            ),
            format!("affinity {}", ["any", "loader"][rng.below(2)]),
            "twin none".to_string(),
            "error BindError".to_string(),
        ];
        header.extend(owned.iter().map(|resource| {
            let transfer = if rng.below(2) == 0 {
                " transfer yes"
            } else {
                ""
            };
            format!(
                "resource {resource} cleanup \"{}_close\"{transfer}",
                resource.to_lowercase()
            )
        }));
        let _ = writeln!(source, "\nbinding {name} from \"lib{name}\" {{");
        for clause in shuffled(rng, header) {
            let _ = writeln!(source, "    {clause}");
        }
        for function in 0..=rng.below(3) {
            let callable = function == 0;
            let mut floats = 0;
            let mut params = Vec::new();
            let mut arguments = Vec::new();
            for at in 0..rng.below(4) {
                let choices = if callable {
                    4
                } else {
                    PARAMS.len() + owned.len()
                };
                let pick = rng.below(choices);
                let (ty, argument) = match PARAMS.get(pick) {
                    Some(&(ty, argument)) => (ty.to_string(), argument.to_string()),
                    None => (
                        format!("read {}", owned[pick - PARAMS.len()]),
                        String::new(),
                    ),
                };
                if ty == "Float" {
                    if floats == 2 {
                        continue;
                    }
                    floats += 1;
                }
                params.push(format!("p{at}: {ty}"));
                arguments.push(argument);
            }
            let returns: Vec<&(&str, &str, bool)> = RETURNS
                .iter()
                .filter(|(ty, _, plain)| {
                    (*plain || !callable) && (!ty.contains("{resource}") || !owned.is_empty())
                })
                .collect();
            let (ty, word, _) = returns[rng.below(returns.len())];
            let ty = ty.replace("{resource}", owned.first().map_or("", String::as_str));
            let uses = if !callable && rng.below(3) == 0 {
                " uses io"
            } else {
                ""
            };
            let _ = writeln!(
                source,
                "\n    fn f{function}({}){ty}{uses}",
                params.join(", ")
            );
            let clauses = vec![
                format!("symbol \"{name}_f{function}\""),
                format!("returns {word}"),
                "callbacks none".to_string(),
                "reentrancy none".to_string(),
            ];
            for clause in shuffled(rng, clauses) {
                let _ = writeln!(source, "        {clause}");
            }
            if callable {
                let call = format!("    let _ = {name}.f0({})\n", arguments.join(", "));
                let (caller, reaches) = match rng.below(4) {
                    0 => (&mut main, true),
                    1 => (&mut helper, true),
                    2 => (&mut idle, false),
                    _ => continue,
                };
                caller.push_str(&call);
                if reaches {
                    reached.insert(format!("main.{name}"));
                }
            }
        }
        source.push_str("}\n");
    }
    let _ = writeln!(
        source,
        "\nfn helper() {{\n{helper}}}\n\nfn idle() {{\n{idle}}}\n\nfn main() {{\n{main}    helper()\n}}"
    );
    Generated {
        source,
        reached,
        resources,
    }
}

/// The module's errors, syntax and checking, with their spans; or why checking it panicked.
fn errors(source: &str) -> Result<Vec<(&'static str, Span)>, String> {
    let source = source.to_string();
    catch_unwind(AssertUnwindSafe(|| {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source).expect("a module analyzes"),
        ])
        .expect("the prelude loads");
        let checked = project::check_modules(&modules, 0).expect("the module checks");
        modules
            .iter()
            .filter(|module| !module.is_standard())
            .flat_map(ModuleData::syntax_diagnostics)
            .chain(
                modules
                    .iter()
                    .zip(checked.module_tables())
                    .filter(|(module, _)| !module.is_standard())
                    .flat_map(|(_, tables)| tables.diagnostics.iter().cloned()),
            )
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .map(|diagnostic| (diagnostic.code, diagnostic.span))
            .collect()
    }))
    .map_err(|_| "checking it panicked".to_string())
}

/// What the module's bindings mean: each binding as the wrappers read it, and the signatures they resolve to.
fn meaning(source: &str) -> Result<String, String> {
    let source = source.to_string();
    catch_unwind(AssertUnwindSafe(|| {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source).expect("a module analyzes"),
        ])
        .expect("the prelude loads");
        let mut meaning = String::new();
        for module in modules.iter().filter(|module| !module.is_standard()) {
            let ast = module.ast();
            for item in &ast.items {
                if let Item::Foreign(def) = item {
                    let _ = writeln!(meaning, "{:?}", wizc::foreign::binding::read(def, ast));
                }
            }
        }
        let signatures = dump::signatures(&modules).expect("the signatures resolve");
        for line in signatures.lines() {
            let words: Vec<&str> = line
                .split(' ')
                .filter(|word| word.parse::<u32>().is_err())
                .collect();
            meaning.push_str(&words.join(" "));
            meaning.push('\n');
        }
        meaning
    }))
    .map_err(|_| "reading its meaning panicked".to_string())
}

fn formatted(source: &str) -> Result<Option<String>, String> {
    catch_unwind(|| wizc::fmt::format(source).ok())
        .map_err(|_| "formatting it panicked".to_string())
}

/// The spans of the module's binding declarations.
fn declarations(source: &str) -> Vec<Span> {
    let module =
        project::analyze_source("main", "main.wzi", source.to_string()).expect("a module analyzes");
    module
        .ast()
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Foreign(def) => Some(def.span),
            _ => None,
        })
        .collect()
}

// Properties of a declaration and its one-token mutants, as Hephaestus holds each mutant to the checker's verdict
// (Chaliasos et al., PLDI 2022): a generated declaration formats to text that parses to the same bindings and
// formats to itself, checks, and lowers to an image that verifies and whose derived launch names exactly the
// bindings `main` reaches; a mutant is refused at a span inside its declaration, or its every token counts.
fn violation(generated: &Generated, rng: &mut Rng, mutations: usize) -> Option<String> {
    let source = &generated.source;
    match errors(source) {
        Ok(found) if found.is_empty() => {}
        Ok(found) => return Some(format!("the generated module does not check: {found:?}")),
        Err(why) => return Some(why),
    }
    let canonical = match formatted(source) {
        Ok(Some(canonical)) => canonical,
        Ok(None) => return Some("the generated module does not format".to_string()),
        Err(why) => return Some(why),
    };
    if formatted(&canonical) != Ok(Some(canonical.clone())) {
        return Some(format!(
            "formatting is not idempotent\n--- formatted\n{canonical}"
        ));
    }
    if meaning(&canonical) != meaning(source) {
        return Some(format!(
            "the formatted module means something else\n--- formatted\n{canonical}\n--- original\n{:?}\n--- formatted\n{:?}",
            meaning(source),
            meaning(&canonical)
        ));
    }
    if let Some(why) = launch_names_the_reach(generated) {
        return Some(why);
    }
    let original = meaning(source);
    let mutable = Mutable::of(source);
    for _ in 0..mutations {
        let Mutant {
            text: mutant,
            from,
            to,
            change,
        } = mutable.mutant(rng);
        let shown = || format!("{change}\n--- mutant\n{mutant}");
        let found = match errors(&mutant) {
            Ok(found) => found,
            Err(why) => return Some(format!("{why}: {}", shown())),
        };
        let mutant_text = match formatted(&mutant) {
            Ok(text) => text,
            Err(why) => return Some(format!("{why}: {}", shown())),
        };
        let inside = found
            .iter()
            .any(|(_, span)| from <= span.start as i64 && span.end as i64 <= to);
        if inside {
            continue;
        }
        if let Some(text) = &mutant_text
            && formatted(text) != Ok(Some(text.clone()))
        {
            return Some(format!(
                "formatting the mutant is not idempotent: {}",
                shown()
            ));
        }
        let read = meaning(&mutant);
        if let Err(why) = &read {
            return Some(format!("{why}: {}", shown()));
        }
        if read == original && mutant_text.as_ref() != Some(&canonical) {
            return Some(format!(
                "a mutant was accepted with the meaning of the original, so its changed token counts for nothing: {}",
                shown()
            ));
        }
        if let Some(text) = &mutant_text
            && meaning(text) != read
        {
            return Some(format!(
                "the formatted mutant means something else: {}",
                shown()
            ));
        }
    }
    None
}

/// A module's binding declarations and the tokens in them a mutation may replace.
struct Mutable<'source> {
    source: &'source str,
    declarations: Vec<Span>,
    tokens: Vec<Span>,
}

/// A one-token mutant, the span its declaration covers in it, and what changed.
struct Mutant {
    text: String,
    from: i64,
    to: i64,
    change: String,
}

impl<'source> Mutable<'source> {
    fn of(source: &'source str) -> Self {
        let lexed = syntax::lex(source, Level::CURRENT).expect("the module lexes");
        let declarations = declarations(source);
        let tokens = lexed
            .tokens
            .iter()
            .map(|token| token.span)
            .filter(|span| {
                !source[span.start as usize..span.end as usize]
                    .trim()
                    .is_empty()
                    && declarations
                        .iter()
                        .any(|within| within.start <= span.start && span.end <= within.end)
            })
            .collect();
        Self {
            source,
            declarations,
            tokens,
        }
    }

    /// One token deleted, doubled or replaced by a word of the vocabulary.
    fn mutant(&self, rng: &mut Rng) -> Mutant {
        let source = self.source;
        let token = self.tokens[rng.below(self.tokens.len())];
        let (start, end) = (token.start as usize, token.end as usize);
        let word = VOCABULARY[rng.below(VOCABULARY.len())];
        let replacement = match rng.below(3) {
            0 => String::new(),
            1 => format!("{} {}", &source[start..end], &source[start..end]),
            _ => word.to_string(),
        };
        let text = format!("{}{replacement}{}", &source[..start], &source[end..]);
        let shift = replacement.len() as i64 - (end - start) as i64;
        let declaration = self
            .declarations
            .iter()
            .find(|span| span.start as usize <= start && end <= span.end as usize)
            .expect("the token lies in a declaration");
        Mutant {
            text,
            from: declaration.start as i64,
            to: declaration.end as i64 + shift,
            change: format!(
                "`{}` at {start}..{end} written as {replacement:?}",
                &source[start..end]
            ),
        }
    }
}

/// Each seed's generated modules, then each one's mutants, labeled, for holding two compilers to one answer on them.
pub(super) fn sources(seeds: &[u64], cases: usize, mutations: usize) -> Vec<(String, String)> {
    let mut sources = Vec::new();
    for &seed in seeds {
        let mut rng = Rng(seed ^ 0x4249_4e44);
        for case in 0..cases {
            let generated = generate(&mut rng);
            let mutable = Mutable::of(&generated.source);
            let mut mutations_rng = Rng(seed ^ case as u64);
            for at in 0..mutations {
                let mutant = mutable.mutant(&mut mutations_rng);
                sources.push((
                    format!("bindings seed {seed} case {case} mutant {at}"),
                    mutant.text,
                ));
            }
            sources.push((
                format!("bindings seed {seed} case {case}"),
                generated.source,
            ));
        }
    }
    sources
}

/// The image of the module verifies, and a launch from it refuses exactly the reached bindings until each is
/// granted, then names exactly them; a grant naming another binding is refused.
fn launch_names_the_reach(generated: &Generated) -> Option<String> {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", generated.source.clone()).ok()?,
    ])
    .ok()?;
    let checked = project::check_modules(&modules, 0).ok()?;
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let program = match vm::compile(&checked, &units) {
        Ok(program) => program,
        Err(error) => return Some(format!("the module does not compile: {error}")),
    };
    let image = match wizir::image::encode(&program).map(|bytes| wizir::image::decode(&bytes)) {
        Ok(Ok(image)) => image,
        other => {
            return Some(format!(
                "the module's image does not verify: {:?}",
                other.err()
            ));
        }
    };
    let denied = Allowance::parse(&[], true).expect("a deny-all allowance");
    let withheld: BTreeSet<String> = match Launch::derive(&image, &denied) {
        Ok(_) => BTreeSet::new(),
        Err(refusal) => refusal
            .withheld
            .native
            .into_iter()
            .map(|reach| reach.binding)
            .collect(),
    };
    if withheld != generated.reached {
        return Some(format!(
            "a deny-all launch withholds the bindings {withheld:?}, and `main` reaches {:?}",
            generated.reached
        ));
    }
    let flags: Vec<String> = generated
        .reached
        .iter()
        .map(|binding| format!("native:{binding}"))
        .collect();
    let granted = Allowance::parse(&flags, true).expect("native grants parse");
    match Launch::derive(&image, &granted) {
        Ok(launch) => {
            let named: BTreeSet<String> = launch
                .natives()
                .iter()
                .map(|reach| reach.binding.clone())
                .collect();
            if named != generated.reached {
                return Some(format!("a launch granting {flags:?} names {named:?}"));
            }
        }
        Err(refusal) => return Some(format!("granting {flags:?} is refused: {refusal:?}")),
    }
    let mut stray = flags;
    stray.push("native:main.unreached".to_string());
    let stray_allowance = Allowance::parse(&stray, true).expect("native grants parse");
    if Launch::derive(&image, &stray_allowance).is_ok() {
        return Some(format!(
            "a launch granting the unreached {stray:?} was admitted"
        ));
    }
    None
}

pub(super) fn assert_bindings(cases: usize, mutations: usize) {
    let counts = per_seed(SEEDS, |seed| {
        let mut rng = Recorded {
            inner: Rng(seed ^ 0x4249_4e44),
            choices: Vec::new(),
        };
        let (mut resources, mut reached) = (0, 0);
        for case in 0..cases {
            rng.choices.clear();
            let generated = generate(&mut rng);
            let broken = |choices: &[usize]| {
                let generated = generate(&mut Replayed { choices, at: 0 });
                violation(&generated, &mut Rng(seed ^ case as u64), mutations)
            };
            if let Some(why) = broken(&rng.choices) {
                let kind: String = why.chars().take(32).collect();
                let smallest = shrink::smallest_choices(&rng.choices, |choices| {
                    broken(choices).is_some_and(|again| again.starts_with(&kind))
                });
                let why = broken(&smallest).unwrap_or(why);
                let module = generate(&mut Replayed {
                    choices: &smallest,
                    at: 0,
                });
                panic!(
                    "seed {seed}, case {case}: {why}\n--- module\n{}",
                    module.source
                );
            }
            resources += usize::from(generated.resources > 0);
            reached += usize::from(!generated.reached.is_empty());
        }
        (resources, reached)
    });
    let resources: usize = counts.iter().map(|(resources, _)| resources).sum();
    let reached: usize = counts.iter().map(|(_, reached)| reached).sum();
    eprintln!(
        "bindings: {} generated modules, {resources} with a resource clause, {reached} reaching a binding, {mutations} mutants each",
        SEEDS.len() * cases
    );
}
