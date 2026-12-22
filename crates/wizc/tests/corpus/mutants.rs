use super::*;

/// One violation written into an accepted program, and the code the checker must refuse it with.
struct Mutant {
    rule: &'static str,
    code: &'static str,
    source: String,
}

fn spliced(source: &str, at: usize, end: usize, text: &str) -> String {
    format!("{}{text}{}", &source[..at], &source[end..])
}

/// Rejection mutations as Hephaestus overwrites types (Chaliasos et al., PLDI 2022), each at a site the program
/// already has: a `print` in a function with no `uses` and no hole, a task given the function's
/// console, the first place of a two-place `inout` call passed for the second as well, and a resource's `close`
/// repeated or made conditional.
fn mutants(source: &str, module: &ast::Module) -> Vec<Mutant> {
    let mut mutants = Vec::new();
    for item in module.written_items() {
        let Item::Fn(function) = item else {
            continue;
        };
        let body = module.expr(function.body);
        if function.conformance.is_some()
            || module.is_generated_expr(function.body)
            || !source[body.span.start as usize..].starts_with('{')
        {
            continue;
        }
        let open = body.span.start as usize + 1;
        let holed = module.exprs.iter().any(|expr| {
            matches!(expr.kind, ExprKind::Hole)
                && body.span.start <= expr.span.start
                && expr.span.end <= body.span.end
        });
        if function.uses.is_none() && !holed {
            mutants.push(Mutant {
                rule: "effect",
                code: "missing-effect",
                source: spliced(source, open, open, "\n    print(\"mutant\")"),
            });
        }
        for param in &function.params {
            let ty = module.ty(param.ty).span;
            let pat = module.pat(param.pat).span;
            let name = &source[pat.start as usize..pat.end as usize];
            let console = match &source[ty.start as usize..ty.end as usize] {
                "io.Console" => name.to_string(),
                "Caps" => format!("io.console({name})"),
                _ => continue,
            };
            let task = format!(
                "\n    scope {{\n        let mutant = spawn io.print({console}, \"mutant\")\n        mutant.join()\n    }}"
            );
            let mutated = spliced(source, open, open, &task);
            mutants.push(Mutant {
                rule: "capability crossing",
                code: "capability-crossing",
                source: if source.contains("import std.io\n") {
                    mutated
                } else {
                    format!("import std.io\n{mutated}")
                },
            });
        }
    }
    for expr in module
        .exprs
        .iter()
        .enumerate()
        .filter(|(at, _)| !module.is_generated_expr(wizir::ids::ExprId(*at as u32)))
        .map(|(_, expr)| expr)
    {
        let (ExprKind::Call { args, .. } | ExprKind::MethodCall { args, .. }) = &expr.kind else {
            continue;
        };
        let places: Vec<_> = args
            .iter()
            .filter(|arg| arg.by_ref)
            .map(|arg| module.expr(arg.value).span)
            .collect();
        if let [first, second, ..] = places[..] {
            let place = &source[first.start as usize..first.end as usize];
            mutants.push(Mutant {
                rule: "exclusivity",
                code: "exclusivity",
                source: spliced(source, second.start as usize, second.end as usize, place),
            });
        }
    }
    let mut at = 0;
    for line in source.split_inclusive('\n') {
        let statement = line.trim();
        let closes = statement
            .strip_prefix("close(")
            .and_then(|rest| rest.strip_suffix(')'))
            .is_some_and(|name| {
                !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            });
        if closes {
            mutants.push(Mutant {
                rule: "linearity, a second close",
                code: "use-after-move",
                source: spliced(source, at, at, line),
            });
            let indent = &line[..line.len() - line.trim_start().len()];
            mutants.push(Mutant {
                rule: "linearity, a close on one path",
                code: "resource-not-consumed",
                source: spliced(
                    source,
                    at,
                    at + line.len(),
                    &format!("{indent}if 1 < 2 {{\n    {line}{indent}}}\n"),
                ),
            });
        }
        at += line.len();
    }
    mutants
}

/// Why `mutant` is not refused with its rule's code, or nothing when it is.
fn not_refused(case: &Case, mutant: &Mutant) -> Option<String> {
    let changed = case
        .source
        .lines()
        .zip(mutant.source.lines())
        .position(|(before, after)| before != after)
        .unwrap_or(0);
    let site: Vec<&str> = mutant.source.lines().skip(changed).take(4).collect();
    let module = analyzed_at(&case.name, &case.file, mutant.source.clone(), case.level);
    let syntax = module.syntax_diagnostics();
    if !syntax.is_empty() {
        let codes: Vec<_> = syntax.iter().map(|diagnostic| diagnostic.code).collect();
        return Some(format!(
            "the {} mutant at line {} does not parse: {codes:?}",
            mutant.rule,
            changed + 1
        ));
    }
    let modules = project::with_prelude(vec![module]).expect("the prelude loads");
    let checked = project::check_modules(&modules, 0).expect("the mutant checks");
    let codes: BTreeSet<&str> = modules
        .iter()
        .zip(checked.module_tables())
        .filter(|(module, _)| !module.is_prelude())
        .flat_map(|(_, tables)| &tables.diagnostics)
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .map(|diagnostic| diagnostic.code)
        .collect();
    (!codes.contains(mutant.code)).then(|| {
        format!(
            "the {} mutant at line {} is refused with {codes:?}, not `{}`:\n    {}",
            mutant.rule,
            changed + 1,
            mutant.code,
            site.join("\n    ")
        )
    })
}

fn mutants_refused(sample: usize, first: bool) {
    let cases = cases();
    let accepted =
        |case: &Case| matches!(case.mode, Mode::Run | Mode::Check) && case.project.is_none();
    let programs = cases
        .iter()
        .filter(|case| accepted(case))
        .step_by(sample)
        .count();
    let written = Mutex::new(BTreeMap::<&str, usize>::new());
    let failures = on_workers_where(&cases, sample, accepted, |case| {
        let module = analyzed_at(&case.name, &case.file, case.source.clone(), case.level);
        let mut rules = BTreeSet::new();
        mutants(&case.source, module.ast())
            .iter()
            .filter(|mutant| !first || rules.insert(mutant.rule))
            .filter_map(|mutant| {
                *written.lock().unwrap().entry(mutant.rule).or_default() += 1;
                not_refused(case, mutant)
            })
            .collect()
    });
    eprintln!(
        "mutants: {:?} written into {} programs, {} not refused",
        written.into_inner().unwrap(),
        programs,
        failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_sample_of_rule_violations_is_refused_with_its_code() {
    mutants_refused(4, true);
}

#[test]
#[ignore = "every mutant of every program, run by the nightly soak"]
fn every_rule_violation_is_refused_with_its_code() {
    mutants_refused(1, false);
}
