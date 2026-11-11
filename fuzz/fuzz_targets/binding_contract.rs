use wizc::ast::{ForeignKind, Item};
use wizc::foreign::binding::Binding;
use wizc::foreign::contract::{MAX_ARGUMENTS, MAX_FLOATS, Reason, validate};
use wizc::foreign::native::call::{argument_classes, prepare};
use wizc::foreign::native::shapes::Class;
use wizc::interp::value::Value;

fn main() {
    let data = wizards_ink_fuzz::input();
    let source = wizards_ink_fuzz::source(&data, 0, 16 * 1024);
    let Ok(module) = wizc::project::analyze_source("main", "main.wzi", source.clone()) else {
        return;
    };
    let unit = module.unit();
    for item in unit.ast.written_items() {
        let Item::Foreign(def) = item else {
            continue;
        };
        let findings = validate(def, unit.ast);
        assert_eq!(
            findings,
            validate(def, unit.ast),
            "validation is a function"
        );
        for finding in &findings {
            assert!(!finding.code.is_empty() && !finding.message.is_empty());
            assert!(finding.span.start <= finding.span.end);
            assert!((finding.span.end as usize) <= source.len());
            match finding.reason {
                Some(reason) => {
                    assert!(Reason::ALL.contains(&reason));
                    assert_eq!(finding.code, "unsupported-boundary");
                    assert!(
                        finding
                            .message
                            .contains(&format!("reason `{}`", reason.name()))
                    );
                }
                None => assert_ne!(finding.code, "unsupported-boundary"),
            }
            assert_eq!(finding.diagnostic().code, finding.code);
        }
        if findings.is_empty() && def.kind == ForeignKind::Binding {
            let binding = Binding::read(def, unit.ast).expect("a clean binding reads");
            for function in &binding.functions {
                let classes = argument_classes(function);
                assert!(
                    classes.len() <= MAX_ARGUMENTS
                        && classes.iter().filter(|class| **class != Class::I).count() <= MAX_FLOATS,
                    "the table holds every clean shape"
                );
                let values: Vec<Value> = data
                    .iter()
                    .cycle()
                    .take(function.params.len())
                    .map(|byte| match byte % 5 {
                        0 => Value::Int(i64::from(*byte) - 100),
                        1 => Value::Bool(byte & 1 == 1),
                        2 => Value::Float(f64::from(*byte)),
                        3 => Value::str(
                            source
                                .get(..usize::from(*byte).min(source.len()))
                                .unwrap_or(""),
                        ),
                        _ => Value::unit(),
                    })
                    .collect();
                let _ = prepare(function, &values);
            }
        }
    }
}
