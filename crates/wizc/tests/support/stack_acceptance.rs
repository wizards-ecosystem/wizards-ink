use wizc::api::Session;
use wizc::stack_profile::{Report, inputs, measure};
use wizc::{docgen, fmt, project, vm};

pub(super) fn exercise() -> Vec<Report> {
    inputs::cases()
        .into_iter()
        .map(|(label, source)| {
            let ((), report) = measure(label, || exercise_case(label, &source));
            for phase in [
                "syntax.parse",
                "lower.walk",
                "check.infer",
                "fmt.build",
                "fmt.walk",
                "fmt.render",
                "query.hover",
                "query.edit",
                "docs.collect",
                "docs.render",
                "vm.compile",
                "vm.run",
                "native.prepare",
            ] {
                assert!(report.sites.contains_key(phase), "{label}: missing {phase}");
            }
            if label == "native-scalar-loop" {
                assert!(report.sites.contains_key("native.proof.scalar"));
            }
            report
        })
        .collect()
}

fn exercise_case(label: &str, source: &str) {
    let formatted = fmt::format(source)
        .unwrap_or_else(|diagnostics| panic!("{label}: lawful nesting formats: {diagnostics:?}"));
    assert_eq!(
        fmt::format(&formatted).expect("canonical format"),
        formatted
    );
    let module = project::analyze_source("main", "main.wzi", source.to_string()).unwrap();
    let mut session = Session::from_modules(vec![module], 0).unwrap();
    assert!(
        session.diagnostics().unwrap().is_empty(),
        "{label}: checked diagnostics"
    );
    let at = source
        .rfind("value")
        .or_else(|| source.rfind("limit"))
        .expect("query name") as u32;
    let hover = session
        .hover("main.wzi", at)
        .expect("hover query")
        .expect("binding or parameter hover");
    assert!(hover.ty.is_some(), "{label}: hover type");
    let expected_lists = match label {
        "maximal-type-nesting" => 255,
        "maximal-list-nesting" => 253,
        "inferred-type-node-limit" => 511,
        _ => 0,
    };
    assert_eq!(
        hover.ty.as_deref().expect("type").matches("List<").count(),
        expected_lists
    );
    assert!(session.type_at("main.wzi", at).unwrap().is_some());
    assert!(!session.symbols("main.wzi", at).unwrap().is_empty());
    assert!(session.holes().unwrap().is_empty());
    assert_eq!(
        session
            .format("main.wzi")
            .expect("open source")
            .expect("format"),
        formatted
    );
    assert!(!docgen::collect(&session, docgen::Visibility::IncludingPrivate).is_empty());
    assert!(docgen::render(&session, docgen::Visibility::IncludingPrivate).contains("main"));
    assert!(session.edit("main.wzi", &formatted).unwrap());
    assert!(
        session.diagnostics().unwrap().is_empty(),
        "{label}: edited diagnostics"
    );
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&session.checked, &units).expect("valid bytecode");
    let native = wizc::native::NativeProgram::compile(&program).expect("native preparation");
    if label == "native-scalar-loop" {
        assert!(
            program
                .bodies()
                .iter()
                .enumerate()
                .any(|(index, body)| body.name == "sum"
                    && native.supports(vm::code::BodyId(index as u32)))
        );
    }
    let mut output = Vec::new();
    vm::run_main(
        &session.checked,
        &units,
        vec!["main".to_string()],
        wizc::interp::eval::TEST_SEED,
        &mut output,
    )
    .expect("ordinary VM execution");
    let expected: &[u8] = if label == "native-scalar-loop" {
        b"199990000\n"
    } else {
        b""
    };
    assert_eq!(output, expected, "{label}: VM output");
}
