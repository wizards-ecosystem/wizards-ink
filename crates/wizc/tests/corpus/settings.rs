use super::*;

/// `main` gives what it gives on the VM with no frame reuse or no scalar propagation, on native code without
/// either, and on unoptimized native code: settings that must not change a program, compared as Csmith compares optimization levels (Yang et al.,
/// PLDI 2011) and wasmtime's differential fuzzing compares configurations.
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
    drop(units);
    unpooled.without_frame_reuse();
    let vm = observe(&built, case, Engine::Vm);
    let mut runs = vec![
        (
            "the VM without frame reuse",
            Ok(observe(&built, case, Engine::Compiled(&unpooled))),
        ),
        (
            "the VM without scalar propagation",
            Ok(observe(&built, case, Engine::Compiled(&unpropagated))),
        ),
    ];
    for (setting, program, native) in [
        (
            "unoptimized native code",
            &built.program,
            NativeProgram::compile_unoptimized(&built.program),
        ),
        (
            "native code without frame reuse",
            &unpooled,
            NativeProgram::compile(&unpooled),
        ),
        (
            "native code without scalar propagation",
            &unpropagated,
            NativeProgram::compile(&unpropagated),
        ),
    ] {
        runs.push((
            setting,
            native.map(|native| observe(&built, case, Engine::Native(program, &native))),
        ));
    }
    runs.into_iter()
        .filter_map(|(setting, run)| match run {
            Ok(observed) if observed == vm => None,
            Ok(observed) => Some(format!(
                "{setting} diverged\n  vm: {vm:?}\n  {setting}: {observed:?}"
            )),
            Err(error) => Some(format!("{setting}: native lowering failed: {error}")),
        })
        .collect()
}

#[test]
fn a_sample_of_programs_behaves_alike_under_every_engine_setting() {
    let failures = on_workers(&cases(), 16, settings_agree);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "every program, run by the nightly soak"]
fn every_program_behaves_alike_under_every_engine_setting() {
    let failures = on_workers(&cases(), 1, settings_agree);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
