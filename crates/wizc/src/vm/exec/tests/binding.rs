use super::*;

use crate::foreign::component::{LockedLibrary, Sources};
use crate::foreign::native::libraries::host_triple;
use crate::interp::value::FnValue;

const C: &str =
    "long long held(const char *text) { long long n = 0; while (text[n]) n++; return n; }\n";

const SOURCE: &str = r#"
enum E {
    X
}

fn from_code(code: Int64) -> E {
    X
}

binding held from "held" {
    abi c
    trust trusted-native
    affinity any
    twin none
    error E

    fn length(text: read String) -> Int
        symbol "held"
        returns value
        blocking none
        callbacks none
        reentrancy none
        cleanup none
}

fn outer(n: Int) -> Int {
    let a = n + 1
    let b = a * 3
    a + b
}

fn called() -> Int {
    held.length("held")
}

fn main() {
}
"#;

fn library() -> LockedLibrary {
    let dir = std::env::temp_dir().join(format!("wizc-binding-unit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("held.c");
    std::fs::write(&source, C).unwrap();
    let path = dir.join("held.so");
    let status = std::process::Command::new("cc")
        .args(["-shared", "-fPIC", "-o"])
        .arg(&path)
        .arg(&source)
        .status()
        .expect("a C compiler named `cc` is needed to build the native fixtures");
    assert!(status.success());
    LockedLibrary {
        library: "held".to_string(),
        triple: host_triple(),
        sha256: Sources::digest_of(&std::fs::read(&path).unwrap()),
        path,
    }
}

#[test]
fn cancellation_requested_during_a_native_call_is_held_inside_and_delivered_after() {
    let sources = Sources {
        root: std::env::temp_dir(),
        digests: std::collections::BTreeMap::default(),
        locations: std::collections::BTreeMap::new(),
        libraries: vec![library()],
    };
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", SOURCE.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    let id = |name: &str| {
        FnId(
            checked
                .world
                .fns
                .iter()
                .position(|info| info.name == name)
                .unwrap() as u32,
        )
    };
    let value = |name: &str| {
        let info = checked.world.fn_info(id(name));
        Value::Fn(FnValue {
            module: info.module,
            site: info.site,
        })
    };
    let (mut out, mut err) = (std::io::sink(), std::io::sink());
    let mut driver = crate::runtime::ProductionDriver::new(Vec::new(), 1, &mut out, &mut err);
    let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();
    vm.link_bindings(Some(&sources)).unwrap();
    let outer = program.fns[id("outer").0 as usize];
    let info = program.body(outer);
    vm.push_frame(
        outer,
        vec![Value::Int(4)],
        Vec::new(),
        Ret {
            dst: 0,
            caller_base: usize::MAX,
            writebacks: 0,
            named: true,
            cache_const: None,
        },
        Site {
            module: info.module,
            span: info.span,
        },
        CallAdmission::Guest,
    )
    .unwrap();
    vm.step().unwrap();
    vm.task_mut(0).cancelling = true;
    let held = vm
        .enter_dirty(value("called"), Vec::new())
        .unwrap_or_else(|panic| {
            panic!(
                "a native call is not a cancellation point: {}",
                panic.message
            )
        });
    assert!(matches!(held, Value::Int(4)), "{held:?}");
    assert!(vm.task(0).cancelling, "the request outlives the call");
    let site = Site {
        module: program.body(program.fns[0]).module,
        span: Span::new(0, 0),
    };
    assert!(
        vm.cancellation_checkpoint(site, None),
        "the next checkpoint delivers it"
    );
}

#[test]
fn a_loader_affine_binding_refuses_a_call_from_another_thread_than_its_launch() {
    let sources = Sources {
        root: std::env::temp_dir(),
        digests: std::collections::BTreeMap::default(),
        locations: std::collections::BTreeMap::new(),
        libraries: vec![library()],
    };
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            SOURCE.replace("affinity any", "affinity loader"),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    let id = |name: &str| {
        FnId(
            checked
                .world
                .fns
                .iter()
                .position(|info| info.name == name)
                .unwrap() as u32,
        )
    };
    let value = |name: &str| {
        let info = checked.world.fn_info(id(name));
        Value::Fn(FnValue {
            module: info.module,
            site: info.site,
        })
    };
    let (mut out, mut err) = (std::io::sink(), std::io::sink());
    let mut driver = crate::runtime::ProductionDriver::new(Vec::new(), 1, &mut out, &mut err);
    let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();
    vm.link_bindings(Some(&sources)).unwrap();
    let outer = program.fns[id("outer").0 as usize];
    let info = program.body(outer);
    vm.push_frame(
        outer,
        vec![Value::Int(4)],
        Vec::new(),
        Ret {
            dst: 0,
            caller_base: usize::MAX,
            writebacks: 0,
            named: true,
            cache_const: None,
        },
        Site {
            module: info.module,
            span: info.span,
        },
        CallAdmission::Guest,
    )
    .unwrap();
    vm.step().unwrap();
    let elsewhere = std::thread::spawn(|| std::thread::current().id())
        .join()
        .unwrap();
    vm.natives.loader = Some(elsewhere);
    let refused = vm
        .enter_dirty(value("called"), Vec::new())
        .expect_err("the call is from another thread than the launch linked on");
    assert!(
        refused.message.contains("affinity loader"),
        "{}",
        refused.message
    );
}
