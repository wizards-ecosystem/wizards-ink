//! WZAUDIT: source-bound guest-wrapper counters, with compilation outside the interval.

use std::path::Path;
use wizc::{api::Session, memory, native, runtime, vm};

struct CounterInterval;

impl CounterInterval {
    fn start() -> Self {
        memory::reset_runtime_counters();
        native::reset_transitions();
        Self
    }
}

impl Drop for CounterInterval {
    fn drop(&mut self) {
        memory::stop_runtime_counters();
    }
}

fn observe(source: &Path, cases: &str, backend: &str) -> Result<(), String> {
    let session = Session::open(source).map_err(|error| error.to_string())?;
    if session.checked.has_errors() {
        return Err("source has checking errors".to_string());
    }
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&session.checked, &units).map_err(|error| error.to_string())?;
    let main = session.checked.main_fn().ok_or("source has no main")?;
    let root = program.fn_body(main).ok_or("compiled main body absent")?;
    if !program.body(root).params.is_empty() {
        return Err("observer requires the no-argument comparison wrapper".to_string());
    }
    let compiled_native = if backend == "native" {
        Some(native::NativeProgram::compile(&program)?)
    } else {
        None
    };
    let admissions: Vec<_> = program
        .bodies()
        .iter()
        .enumerate()
        .filter(|(_, body)| !session.checked.world().is_prelude(body.module))
        .map(|(index, body)| {
            serde_json::json!({
                "body": index,
                "name": body.name,
                "complete_native_support": compiled_native.as_ref().map(|compiled|
                    compiled.supports(vm::code::BodyId(index as u32))),
            })
        })
        .collect();
    for phase in ["fresh-process", "after-one-prior-wrapper"] {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = runtime::ProductionDriver::new(
            vec![source.display().to_string(), cases.to_string()],
            0,
            &mut stdout,
            &mut stderr,
        );
        let mut machine = match &compiled_native {
            Some(compiled) => vm::Vm::new_native(&program, &session.checked, &mut driver, compiled),
            None => vm::Vm::new(&program, &session.checked, &mut driver),
        }
        .map_err(|error| error.to_string())?;
        let interval = CounterInterval::start();
        let outcome = machine.call_named_fn(main);
        let failure = outcome.as_ref().err().map(|error| format!("{error:?}"));
        drop(outcome);
        drop(machine);
        drop(driver);
        let counters = memory::runtime_counters();
        let transitions = native::transitions();
        drop(interval);
        let record = serde_json::json!({
            "tag": "WZAUDIT",
            "schema": 1,
            "backend": backend,
            "phase": phase,
            "boundary": "guest wrapper plus guest teardown; includes file reading, parsing, input construction, solver, output formatting; compiler and VM construction excluded",
            "success": failure.is_none(),
            "failure": failure,
            "stdout": String::from_utf8(stdout).map_err(|error| error.to_string())?,
            "stderr": String::from_utf8(stderr).map_err(|error| error.to_string())?,
            "counters": counters,
            "body_admission": admissions,
            "transitions": {
                "call_exits": transitions.call_exits,
                "spawn_exits": transitions.spawn_exits,
                "vm_fallbacks": transitions.vm_fallbacks,
                "region_starts": transitions.region_starts,
                "closure_starts": transitions.closure_starts,
                "exports": transitions.exports,
                "yields": transitions.yields,
                "tree_copies": transitions.tree_copies,
                "tree_copied_fields": transitions.tree_copied_fields,
                "tree_arena_resets": transitions.tree_arena_resets,
                "tree_reclaimed_fields": transitions.tree_reclaimed_fields,
            },
        });
        println!("{record}");
        if failure.is_some() {
            return Err("guest wrapper failed; abnormal interval retained".to_string());
        }
    }
    Ok(())
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 4 || !matches!(args[3].as_str(), "vm" | "native") {
        eprintln!("usage: wizzy-array-observer SOURCE CASES vm|native");
        std::process::exit(2);
    }
    if let Err(error) = observe(Path::new(&args[1]), &args[2], &args[3]) {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::catch_unwind;
    use wizc::interp::value::Value;

    #[test]
    fn ordinary_interval_counts_actual_values_and_stops() {
        let interval = CounterInterval::start();
        let value = Value::str("inside an ordinary observer interval");
        assert!(memory::runtime_counters().allocations > 0);
        drop(value);
        drop(interval);
        let before = memory::runtime_counters();
        let outside = Value::str("outside an ordinary observer interval");
        assert_eq!(memory::runtime_counters(), before);
        drop(outside);
    }

    #[test]
    fn panic_stops_collection_before_the_next_operation() {
        assert!(
            catch_unwind(|| {
                let _interval = CounterInterval::start();
                panic!("observer boundary panic");
            })
            .is_err()
        );
        let before = memory::runtime_counters();
        let outside = Value::str("outside a panicked observer interval");
        assert_eq!(memory::runtime_counters(), before);
        drop(outside);
    }
}
