use std::sync::Arc;

use wizc::foreign::component::Failure;
use wizc::foreign::component::link::{engine, prepare};
use wizc::foreign::declaration::{Declaration, Function, Wit};

const POOL: [&str; 5] = [
    "wasi:filesystem/types@0.2.0",
    "wasi:sockets/tcp@0.2.0",
    "wasi:clocks/wall-clock@0.2.0",
    "wasi:random/random@0.2.0",
    "wasi:cli/environment@0.2.0",
];

fn declaration(imports: bool) -> Declaration {
    let run = Function {
        member: 1,
        name: "run".to_string(),
        params: Vec::new(),
        result: Wit::Unit,
    };
    Declaration {
        name: "probe".to_string(),
        artifact: "probe.wasm".to_string(),
        world: "wizzy:plugin/probe".to_string(),
        imports: imports
            .then(|| Function {
                member: 0,
                name: "log".to_string(),
                params: vec![Wit::Text],
                result: Wit::Unit,
            })
            .into_iter()
            .collect(),
        functions: vec![run],
        resources: Vec::new(),
    }
}

fn main() {
    let data = wizards_ink_fuzz::input();
    let [pool, shape, declares, ..] = data.as_slice() else {
        return;
    };
    let denied: Vec<&str> = POOL
        .iter()
        .enumerate()
        .filter(|(index, _)| pool >> index & 1 == 1)
        .map(|(_, name)| *name)
        .collect();
    let imports_log = shape & 4 != 0;
    let declares_log = declares & 1 != 0;
    let exports_run = shape & 1 != 0;
    let exports_extra = shape & 2 != 0;

    let mut text = String::from("(component\n");
    if imports_log {
        text.push_str("  (import \"log\" (func (param \"line\" string)))\n");
    }
    for name in &denied {
        text.push_str(&format!("  (import \"{name}\" (instance))\n"));
    }
    text.push_str("  (core module $m (func (export \"run\")) (func (export \"walk\")))\n");
    text.push_str("  (core instance $i (instantiate $m))\n");
    if exports_run {
        text.push_str("  (func $run (canon lift (core func $i \"run\")))\n");
        text.push_str("  (export \"run\" (func $run))\n");
    }
    if exports_extra {
        text.push_str("  (func $walk (canon lift (core func $i \"walk\")))\n");
        text.push_str("  (export \"walk\" (func $walk))\n");
    }
    text.push_str(")\n");
    let Ok(bytes) = wat::parse_str(&text) else {
        return;
    };

    let declaration = Arc::new(declaration(declares_log));
    let engine = engine().expect("an engine");
    let outcome = prepare(&engine, Arc::clone(&declaration), &bytes);
    let exact = denied.is_empty()
        && imports_log == declares_log
        && exports_run
        && !exports_extra;
    match outcome {
        Ok(_) => assert!(exact, "admitted a world that is not the declared one:\n{text}"),
        Err(Failure::Refused(refusal)) => {
            assert!(!exact, "refused the declared world: {refusal:?}\n{text}");
            assert!(matches!(
                refusal.code(),
                "component-import-denied" | "component-world-mismatch" | "unsupported-boundary"
            ));
            assert!(!refusal.message(&declaration).is_empty());
            if let wizc::foreign::component::world::Refusal::ImportDenied(name) = &refusal {
                let undeclared_log = imports_log && !declares_log && name == "log";
                assert!(
                    denied.contains(&name.as_str()) || undeclared_log,
                    "a refusal names an import the artifact has: {name}"
                );
            }
        }
        Err(other) => panic!("a valid component was not refused with a closed reason: {other:?}"),
    }
}
