//! A literal the public VM API returns stays readable after its machine and its
//! thread are gone, whichever thread-local destructor runs first ([ADR-0146]).

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use wizc::interp::value::Value;
use wizc::project::{self, ModuleData};
use wizc::runtime::{ProductionDriver, RuntimeDriver};

const SOURCE: &str = include_str!(
    "fixtures/embedded/programs/project/an_import_matches_the_file_name_exactly-02.wzi"
);

thread_local! {
    #[cfg_attr(all(windows, target_env = "gnu"), expect(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static KEPT: RefCell<Option<Kept>> = const { RefCell::new(None) };
}

struct Kept {
    value: Value,
    read: Arc<Mutex<Option<String>>>,
}

impl Drop for Kept {
    fn drop(&mut self) {
        let Value::Str(text) = &self.value else {
            panic!("`hi` returns a string, not {:?}", self.value)
        };
        *self.read.lock().expect("the reader outlives the thread") = Some(text.to_string());
    }
}

#[test]
fn a_literal_from_call_named_fn_is_read_by_a_host_thread_local_destructor() {
    let read = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&read);
    std::thread::spawn(move || {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", SOURCE.to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors());
        let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
        let program = wizc::vm::compile(&checked, &units).expect("executable fixture");
        let hi = checked
            .world()
            .fns
            .iter()
            .position(|info| info.module == checked.entry() && info.name == "hi")
            .expect("the fixture defines `hi`");
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = ProductionDriver::new(Vec::new(), 41, &mut stdout, &mut stderr);
        let value = {
            let mut machine = wizc::vm::Vm::new(&program, &checked, &mut driver)
                .expect("the program matches its check");
            machine
                .call_named_fn(wizc::check::types::FnId(hi as u32))
                .expect("`hi` returns")
        };
        driver.finish();
        KEPT.with(|kept| *kept.borrow_mut() = Some(Kept { value, read: sink }));
    })
    .join()
    .expect("the host thread exits");
    assert_eq!(
        read.lock().expect("the destructor wrote").as_deref(),
        Some("hi")
    );
}
