use super::*;

use crate::foreign::component::Sources;
use crate::interp::value::FnValue;

const WIT: &str = include_str!("../../../../tests/fixtures/component/formatter.wit");
const WAT: &str = include_str!("../../../../tests/fixtures/component/formatter.wat");

const SOURCE: &str = r#"component formatter from "formatter.wasm" {
    world "wizzy:plugin/formatter"
    import log(line: String) uses io
    fn echo(text: String) -> String
    fn half(value: Option<Int32>) -> Option<Int32>
    fn sum(items: List<Uint32>) -> Uint64
    fn echo_bytes(data: Bytes) -> Bytes
    resource Session {
        fn feed(s: read Session, text: String) -> Result<String, String>
        fn width(s: read Session) -> Int32
    }
    fn open(width: Int32) -> Session
    fn finish(s: Session) -> Int32
    fn explode()
}

fn say(line: String) uses io {
    print(line)
}

fn outer(n: Int) -> Int {
    let a = n + 1
    let b = a * 3
    a + b
}

fn called() -> String uses io {
    let plugin = formatter.instantiate(log: say)
    plugin.echo("held")
}

fn main() {
}
"#;

fn artifact() -> Vec<u8> {
    let mut resolve = wit_parser::Resolve::default();
    let package = resolve.push_str("formatter.wit", WIT).unwrap();
    let world = resolve.select_world(&[package], Some("formatter")).unwrap();
    let mut module = wat::parse_str(WAT).unwrap();
    wit_component::embed_component_metadata(
        &mut module,
        &resolve,
        world,
        wit_component::StringEncoding::UTF8,
    )
    .unwrap();
    wit_component::ComponentEncoder::default()
        .module(&module)
        .unwrap()
        .validate(true)
        .encode()
        .unwrap()
}

#[test]
fn cancellation_requested_during_a_call_is_held_inside_and_delivered_after() {
    let bytes = artifact();
    let root = std::env::temp_dir().join(format!("wizc-component-unit-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("formatter.wasm"), &bytes).unwrap();
    let sources = Sources {
        root,
        digests: [("formatter.wasm".to_string(), Sources::digest_of(&bytes))].into(),
        locations: std::collections::BTreeMap::new(),
        libraries: Vec::new(),
    };
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", SOURCE.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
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
    let mut driver = crate::runtime::SimulationDriver::new(1);
    let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();
    vm.set_components(sources);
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
        .expect("a component call is not a cancellation point");
    assert!(matches!(&held, Value::Str(text) if text.as_str() == "held"));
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
