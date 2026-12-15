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
    let mono = match vm::compile_mono(&built.checked, &units) {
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
    failures.extend(native_setting(
        "native code without scalar propagation",
        &vm,
        observe_loaded(&built, case, &mono_unpropagated, true),
    ));
    failures.extend(native_settings(&mut built.with_program(mono), case, &vm));
    failures
}

fn native_setting(
    setting: &str,
    vm: &Observed,
    result: Result<Observed, String>,
) -> Option<String> {
    match result {
        Ok(native) => loaded_divergence(setting, vm, &native),
        Err(error) => Some(format!("{setting}: native lowering failed: {error}")),
    }
}

fn native_settings(built: &mut Built, case: &Case, vm: &Observed) -> Vec<String> {
    let unoptimized = observe_loaded(built, case, &built.program, false);
    built.program.without_frame_reuse();
    let unpooled = observe_loaded(built, case, &built.program, true);
    [
        native_setting("unoptimized native code", vm, unoptimized),
        native_setting("native code without frame reuse", vm, unpooled),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub(super) fn image_settings(mut built: Built, case: &Case, vm: &Observed) -> Vec<String> {
    let mut failures = native_settings(&mut built, case, vm);
    let unpooled = observe(&built, case, Engine::Compiled(&built.program));
    if &unpooled != vm {
        failures.push(format!(
            "the VM without frame reuse diverged\n  vm: {vm:?}\n  without reuse: {unpooled:?}"
        ));
    }
    failures
}

#[test]
#[ignore = "every program, run by the nightly soak"]
fn every_program_behaves_alike_under_every_engine_setting() {
    let failures = on_workers(&cases(), 1, settings_agree);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
