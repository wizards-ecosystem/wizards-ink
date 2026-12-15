use super::*;

fn settings_agree(case: &Case) -> Vec<String> {
    let built = match built_of(case, case.project.as_deref()) {
        Ok(built) => built,
        Err(error) => return vec![error],
    };
    if built.checked.main_entry().is_none() {
        return Vec::new();
    }
    let units: Vec<_> = built.modules.iter().map(|module| module.unit()).collect();
    let mut unpooled = match vm::compile(&built.checked, &units) {
        Ok(program) => program,
        Err(error) => return vec![format!("does not compile: {error}")],
    };
    let unpropagated = match vm::compile_unpropagated(&built.checked, &units) {
        Ok(program) => program,
        Err(error) => return vec![format!("does not compile without propagation: {error}")],
    };
    let mut mono = match vm::compile_mono(&built.checked, &units) {
        Ok(program) => program,
        Err(error) => return vec![format!("mono image does not compile: {error}")],
    };
    let mono_unpropagated = match vm::compile_mono_unpropagated(&built.checked, &units) {
        Ok(program) => program,
        Err(error) => {
            return vec![format!(
                "mono image does not compile without propagation: {error}"
            )];
        }
    };
    drop(units);
    unpooled.without_frame_reuse();
    let vm = observe(&built, case, Engine::Vm);
    let mut failures: Vec<_> = [
        (
            "the VM without frame reuse",
            observe(&built, case, Engine::Compiled(&unpooled)),
        ),
        (
            "the VM without scalar propagation",
            observe(&built, case, Engine::Compiled(&unpropagated)),
        ),
    ]
    .into_iter()
    .filter(|(_, observed)| *observed != vm)
    .map(|(setting, observed)| {
        format!("{setting} diverged\n  vm: {vm:?}\n  {setting}: {observed:?}")
    })
    .collect();
    let unoptimized = observe_loaded(&built, case, &mono, false);
    let unpropagated = observe_loaded(&built, case, &mono_unpropagated, true);
    mono.without_frame_reuse();
    let unpooled = observe_loaded(&built, case, &mono, true);
    for (setting, run) in [
        ("unoptimized native code", unoptimized),
        ("native code without scalar propagation", unpropagated),
        ("native code without frame reuse", unpooled),
    ] {
        match run {
            Ok(native) => failures.extend(loaded_divergence(setting, &vm, &native)),
            Err(error) => failures.push(format!("{setting}: native lowering failed: {error}")),
        }
    }
    failures
}

#[test]
#[ignore = "every program, run by the nightly soak"]
fn every_program_behaves_alike_under_every_engine_setting() {
    let failures = on_workers(&cases(), 1, settings_agree);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
