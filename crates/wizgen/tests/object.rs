use std::path::Path;

use object::{Object, ObjectSection, ObjectSymbol};
use wizc::interp::ModuleUnit;
use wizc::project::{self, ModuleData};
use wizc::vm;

const PROGRAMS: [&str; 3] = [
    "scalar_loops_and_calls_build_ahead_of_time",
    "a_declaration_at_the_inhabitation_limit_holds_values",
    "overloads_declared_after_main_check_through_an_archive",
];

#[test]
fn an_executable_refuses_a_spawn_that_requires_the_vm_scheduler() {
    let program = mono("a_join_after_its_scope_exits_panics");
    let error = wizgen::object(&program, b"", wizgen::Target::LinuxMusl)
        .expect_err("an executable cannot schedule a task");
    assert!(
        error.lines().any(|line| line.ends_with(": Spawn")),
        "{error}"
    );
}

fn mono(name: &str) -> wizir::code::Program {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../wizc/tests/programs/core")
        .join(format!("{name}.wzi"));
    let source = std::fs::read_to_string(&path).expect("corpus source");
    let modules = vec![project::analyze_source("main", "main.wzi", source).expect("parses")];
    let modules = project::with_prelude(modules).expect("prelude");
    let checked = project::check_modules(&modules, 0).expect("checks");
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(ModuleData::unit).collect();
    vm::compile_mono(&checked, &units).expect("mono image")
}

#[test]
fn an_object_is_the_same_bytes_from_each_build_and_exports_only_its_start_and_data() {
    for name in PROGRAMS {
        let launch = name.as_bytes();
        let bytes = wizgen::object(&mono(name), launch, wizgen::Target::LinuxMusl)
            .expect("every body compiles");
        assert_eq!(
            bytes,
            wizgen::object(&mono(name), launch, wizgen::Target::LinuxMusl)
                .expect("every body compiles"),
            "{name}"
        );
        let file = object::File::parse(&*bytes).expect("an object file");
        let mut exported: Vec<_> = file
            .symbols()
            .filter(|symbol| symbol.is_global() && symbol.is_definition())
            .map(|symbol| symbol.name().expect("a symbol name").to_string())
            .collect();
        exported.sort();
        assert_eq!(
            exported,
            ["main", "wizzy_entries", "wizzy_image", "wizzy_launch"],
            "{name}"
        );
        assert!(
            file.symbols()
                .any(|symbol| symbol.name() == Ok("wizbin_main") && symbol.is_undefined()),
            "{name}'s main starts the runtime archive"
        );
        assert!(
            file.symbols()
                .any(|symbol| symbol.name() == Ok("wizzy_body_0")
                    && symbol.is_local()
                    && symbol.is_definition()),
            "{name}'s bodies are local"
        );
        let table = symbol_data(&file, "wizzy_entries");
        let word =
            |at: usize| u64::from_le_bytes(table[at..at + 8].try_into().expect("a word")) as usize;
        let bodies = word(0);
        let facts = 8 * (bodies + 2);
        assert_eq!(table.len(), facts + word(facts - 8), "{name}");
        let parts = wizexec::native::facts::decode(&table[facts..]).expect("the facts decode");
        assert_eq!(parts.bodies.len(), bodies, "{name}");
        let launch_record = symbol_data(&file, "wizzy_launch");
        assert_eq!(&launch_record[8..], launch, "{name}");
    }
}

fn symbol_data<'data>(file: &object::File<'data>, name: &str) -> &'data [u8] {
    let symbol = file
        .symbols()
        .find(|symbol| symbol.name() == Ok(name))
        .expect("the symbol");
    let section = file
        .section_by_index(symbol.section_index().expect("a defined symbol"))
        .expect("its section");
    let data = section.data().expect("section data");
    let start = (symbol.address() - section.address()) as usize;
    &data[start..start + symbol.size() as usize]
}
