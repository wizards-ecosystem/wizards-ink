#![cfg(not(target_family = "wasm"))]

use wasmtime::{Caller, Config, Engine, Linker, Module, Store};
use wizc::project;
use wizrt::WasmConsole;
use wizrt_target_witness::BufferPlatform;
use wizwasm::{Exit, WIZZY, emit};

const SOURCE: &str = include_str!(
    "../../wizc/tests/fixtures/embedded/programs/artifact/compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi"
);

fn write(mut caller: Caller<'_, BufferPlatform>, offset: u32, length: u32) -> i32 {
    let Some(memory) = caller
        .get_export(WIZZY.memory)
        .and_then(|e| e.into_memory())
    else {
        return 1;
    };
    let (bytes, driver) = memory.data_and_store_mut(&mut caller);
    i32::from(
        WasmConsole::Stdout
            .write(driver, bytes, offset, length)
            .is_err(),
    )
}

#[test]
fn compiled_blocks_match_the_vm_and_propagate_a_refused_write() {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", SOURCE.to_owned()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut expected = Vec::new();
    wizc::vm::run_main(
        &checked,
        &units,
        Vec::new(),
        wizc::interp::eval::TEST_SEED,
        &mut expected,
    )
    .unwrap();
    let program = wizc::artifact::lower(&checked, &units).unwrap();
    let engine = Engine::new(Config::new().consume_fuel(true)).unwrap();
    let binary = emit(&program, WIZZY).unwrap();
    let module = Module::from_binary(&engine, &binary).unwrap();
    assert_eq!(module.imports().count(), 1);
    let mut linker = Linker::new(&engine);
    linker.func_wrap(WIZZY.driver, WIZZY.stdout, write).unwrap();
    let mut store = Store::new(&engine, BufferPlatform::default());
    store.set_fuel(100_000).unwrap();
    let instance = linker.instantiate(&mut store, &module).unwrap();
    let main = instance
        .get_typed_func::<(), i32>(&mut store, WIZZY.entry)
        .unwrap();
    assert_eq!(main.call(&mut store, ()).unwrap(), Exit::Success as i32);
    assert_eq!(store.data().stdout().as_bytes(), expected);
    let bytes = "xλ".as_bytes();
    let stderr = WasmConsole::Stderr;
    assert!(stderr.write(store.data_mut(), bytes, u32::MAX, 1).is_err());
    assert!(stderr.write(store.data_mut(), bytes, 1, u32::MAX).is_err());
    assert!(stderr.write(store.data_mut(), bytes, 1, 1).is_err());
    stderr.write(store.data_mut(), bytes, 1, 2).unwrap();
    assert_eq!(store.data().stderr(), "λ");

    let mut refused = Linker::new(&engine);
    refused
        .func_wrap(WIZZY.driver, WIZZY.stdout, |_: i32, _: i32| 1_i32)
        .unwrap();
    let instance = refused.instantiate(&mut store, &module).unwrap();
    let main = instance
        .get_typed_func::<(), i32>(&mut store, WIZZY.entry)
        .unwrap();
    assert_eq!(main.call(&mut store, ()).unwrap(), Exit::Stdout as i32);
    assert_eq!(store.data().stdout().as_bytes(), expected);
}
