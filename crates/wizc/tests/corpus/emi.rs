use super::*;
use wizexec::interp::report::entry_args;
use wizir::span::Span;

/// What checking a single-file case makes of `source` in place of its own, when it checks clean.
fn checked_from(case: &Case, source: String) -> Option<Analysis> {
    let module = analyzed_at(&case.name, &case.file, source, case.level);
    let modules = project::with_prelude(vec![module]).ok()?;
    let checked = project::check_modules(&modules, 0).ok()?;
    let clean = !checked.has_errors()
        && modules
            .iter()
            .all(|module| module.syntax_diagnostics().is_empty());
    clean.then(|| Analysis {
        lossless: true,
        modules,
        checked: Some(checked),
        found: Vec::new(),
        rules: BTreeSet::new(),
    })
}

/// The statements a single-file program writes, by span, the last first and an outer one before those inside it, so a
/// name's uses come before the statement that binds it.
fn statements(module: &ast::Module) -> Vec<Span> {
    let mut spans: Vec<_> = module
        .exprs
        .iter()
        .enumerate()
        .filter(|(at, _)| !module.is_generated_expr(wizir::ids::ExprId(*at as u32)))
        .map(|(_, expr)| expr)
        .filter_map(|expr| match &expr.kind {
            ExprKind::Block(block) => Some(block.statements.iter().map(|statement| statement.span)),
            _ => None,
        })
        .flatten()
        .collect();
    spans.sort_by_key(|span| (std::cmp::Reverse(span.end), span.start));
    spans.dedup();
    spans
}

/// The statements whose instructions one run of `built` never executes. A statement with no instruction of its own shows
/// nothing and is left out.
fn unreached(built: &Built, case: &Case, statements: Vec<Span>) -> Vec<Span> {
    let mut driver = host(case, scheduled_by(ScheduleStrategy::Fifo));
    let mut vm = wizvm::Vm::start(&built.program, &mut driver, ExecutionProfile::default())
        .expect("the recorded run starts");
    vm.enable_coverage()
        .expect("a compiled program has coverage");
    vm.link(&built.launch)
        .unwrap_or_else(|refusal| panic!("the launch is refused: {}", refusal.message));
    let main = built.program.main.expect("the program has a main");
    let _ = vm.call_named_fn_with(main.function, entry_args(main, &built.launch));
    let report = vm.take_coverage().expect("coverage is enabled");
    let module = report
        .sources
        .iter()
        .find(|source| source.source == case.source)
        .expect("the program's source is covered")
        .module;
    statements
        .into_iter()
        .filter(|statement| {
            let mut sites = report
                .sites
                .iter()
                .filter(|site| {
                    site.module == module
                        && statement.start <= site.span.start
                        && site.span.end <= statement.end
                })
                .peekable();
            sites.peek().is_some() && sites.all(|site| site.counts.executions == 0)
        })
        .collect()
}

/// `source` without the disjoint `deleted`, which are ordered from the last to the first.
fn without(source: &str, deleted: &[Span]) -> String {
    let mut shortened = source.to_owned();
    for span in deleted {
        shortened.replace_range(span.start as usize..span.end as usize, "");
    }
    shortened
}

/// Equivalence modulo inputs (Le, Afshari and Su, PLDI 2014): one profiled run shows the statements it never reaches,
/// and a variant without them must still give the recorded run's output on the VM and as native code. A statement the
/// rest no longer checks without is kept.
fn equivalent_modulo_inputs(case: &Case) -> Vec<String> {
    if case.project.is_some() {
        return Vec::new();
    }
    let Ok(built) = built_of(case, None) else {
        return Vec::new();
    };
    if built.checked.main_entry().is_none() {
        return Vec::new();
    }
    let (recorded, counters) = observe_counted(&built, case, Engine::Vm);
    if !vm_counters_balance(&counters) {
        return vec![format!(
            "the recorded VM run has unbalanced ownership: {counters:?}"
        )];
    }
    let module = analyzed_at(&case.name, &case.file, case.source.clone(), case.level);
    let mut deleted: Vec<Span> = Vec::new();
    let mut variant = None;
    for span in unreached(&built, case, statements(module.ast())) {
        if deleted.last().is_some_and(|last| last.start < span.end) {
            continue;
        }
        deleted.push(span);
        match checked_from(case, without(&case.source, &deleted)) {
            Some(analysis) => variant = Some(analysis),
            None => {
                deleted.pop();
            }
        }
    }
    let Some(variant) = variant else {
        return Vec::new();
    };
    EMI_DELETIONS.fetch_add(deleted.len(), Ordering::Relaxed);
    let shortened = without(&case.source, &deleted);
    compared(case, &recorded, &shortened, variant)
        .into_iter()
        .map(|failure| format!("{failure}\n  variant:\n{shortened}"))
        .collect()
}

fn compared(case: &Case, recorded: &Observed, shortened: &str, variant: Analysis) -> Vec<String> {
    let variant = match build(case, variant) {
        Ok(variant) => variant,
        Err(error) => return vec![format!("the variant checks and does not build: {error}")],
    };
    let mut failures = Vec::new();
    let (vm, counters) = observe_counted(&variant, case, Engine::Vm);
    if !same_output(&vm, recorded) || !vm_counters_balance(&counters) {
        failures.push(format!(
            "deleting what the run never reaches changed the VM's run\n  recorded: {recorded:?}\n  variant:  {vm:?}"
        ));
    }
    match mono_of(case, shortened, &variant)
        .and_then(|mono| observe_loaded(&variant, case, &mono, true))
    {
        Ok(native) => failures.extend(loaded_divergence("the native run", recorded, &native)),
        Err(error) => failures.push(format!("native lowering failed: {error}")),
    }
    failures
}

fn same_output(left: &Observed, right: &Observed) -> bool {
    (&left.stdout, &left.stderr, left.exit) == (&right.stdout, &right.stderr, right.exit)
}

static EMI_DELETIONS: AtomicUsize = AtomicUsize::new(0);

#[test]
fn removing_an_unreached_capture_keeps_behavior_and_balanced_owners() {
    let case = cases()
        .into_iter()
        .find(|case| {
            case.label
                .ends_with("a_call_a_scope_failure_prevents_spends_no_fuel.wzi")
        })
        .expect("the unreached capture regression exists");
    let failures = equivalent_modulo_inputs(&case);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn equivalent_without_unreached_code(sample: usize) {
    let cases = cases();
    let programs = cases
        .iter()
        .filter(|case| runs(case))
        .step_by(sample)
        .count();
    let failures = on_workers(&cases, sample, equivalent_modulo_inputs);
    eprintln!(
        "emi: {} statements deleted across {} programs",
        EMI_DELETIONS.load(Ordering::Relaxed),
        programs
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_sample_of_programs_runs_alike_without_code_its_run_never_reaches() {
    equivalent_without_unreached_code(32);
}

#[test]
#[ignore = "every program, run by the nightly soak"]
fn every_program_runs_alike_without_code_its_run_never_reaches() {
    equivalent_without_unreached_code(1);
}
