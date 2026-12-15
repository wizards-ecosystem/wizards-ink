use super::*;

/// A single-file case compiled from `source` in place of its own, when it checks clean.
fn built_from(case: &Case, source: String) -> Result<Built, String> {
    let module = analyzed_at(&case.name, &case.file, source, case.level);
    let modules = project::with_prelude(vec![module]).map_err(|error| error.to_string())?;
    let checked = project::check_modules(&modules, 0).map_err(|error| error.to_string())?;
    if checked.has_errors()
        || modules
            .iter()
            .any(|module| !module.syntax_diagnostics().is_empty())
    {
        return Err("does not check".to_string());
    }
    build(
        case,
        Analysis {
            lossless: true,
            modules,
            checked: Some(checked),
            found: Vec::new(),
            rules: BTreeSet::new(),
        },
    )
}

/// The statements a single-file program writes, by span, outermost first.
fn statements(module: &ast::Module) -> Vec<wizir::span::Span> {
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
    spans.sort_by_key(|span| (span.start, std::cmp::Reverse(span.end)));
    spans.dedup();
    spans
}

/// Equivalence modulo inputs (Le, Afshari and Su, PLDI 2014): a statement the recorded run never reaches, which a
/// probe that would panic there shows, is deleted, and the variant must still give the recorded run's output on
/// the VM and as native code. A deletion that no longer checks is no variant.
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
    let recorded = observe(&built, case, Engine::Vm);
    let module = analyzed_at(&case.name, &case.file, case.source.clone(), case.level);
    let source = &case.source;
    let mut failures = Vec::new();
    for span in statements(module.ast()) {
        let (start, end) = (span.start as usize, span.end as usize);
        let line = source[..start].rfind('\n').map_or(0, |at| at + 1);
        let indent = &source[line..start];
        if !indent.chars().all(|c| c == ' ') {
            continue;
        }
        let probe = format!(
            "{}panic(\"{EMI_PROBE}\")\n{indent}{}",
            &source[..start],
            &source[start..]
        );
        let Ok(probed) = built_from(case, probe) else {
            continue;
        };
        if observe(&probed, case, Engine::Vm) != recorded {
            continue;
        }
        let Ok(variant) = built_from(case, format!("{}{}", &source[..start], &source[end..]))
        else {
            continue;
        };
        EMI_VARIANTS.fetch_add(1, Ordering::Relaxed);
        let deleted = source[start..end].lines().next().unwrap_or_default();
        let vm = observe(&variant, case, Engine::Vm);
        if vm != recorded {
            failures.push(format!(
                "deleting the unreached `{deleted}` at byte {start} changed the VM's run\n  recorded: {recorded:?}\n  variant:  {vm:?}"
            ));
        }
        let units: Vec<_> = variant.modules.iter().map(ModuleData::unit).collect();
        let native = vm::compile_mono(&variant.checked, &units)
            .map_err(|error| error.to_string())
            .and_then(|mono| observe_loaded(&variant, case, &mono, true));
        drop(units);
        match native {
            Ok(native) => {
                if let Some(divergence) = loaded_divergence("the native run", &recorded, &native) {
                    failures.push(format!(
                        "deleting the unreached `{deleted}` at byte {start}: {divergence}"
                    ));
                }
            }
            Err(error) => failures.push(format!(
                "deleting the unreached `{deleted}` at byte {start}: native lowering failed: {error}"
            )),
        }
    }
    failures
}

const EMI_PROBE: &str = "an unreached statement was reached";

static EMI_VARIANTS: AtomicUsize = AtomicUsize::new(0);

fn equivalent_without_unreached_code(sample: usize) {
    let cases = cases();
    let programs = cases
        .iter()
        .filter(|case| runs(case))
        .step_by(sample)
        .count();
    let failures = on_workers(&cases, sample, equivalent_modulo_inputs);
    eprintln!(
        "emi: {} variants of {} programs",
        EMI_VARIANTS.load(Ordering::Relaxed),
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
