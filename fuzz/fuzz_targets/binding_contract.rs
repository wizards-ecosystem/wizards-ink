use wizc::ast::Item;
use wizc::foreign::contract::{Reason, validate};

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
        assert_eq!(findings, validate(def, unit.ast), "validation is a function");
        for finding in &findings {
            assert!(!finding.code.is_empty() && !finding.message.is_empty());
            assert!(finding.span.start <= finding.span.end);
            assert!((finding.span.end as usize) <= source.len());
            match finding.reason {
                Some(reason) => {
                    assert!(Reason::ALL.contains(&reason));
                    assert_eq!(finding.code, "unsupported-boundary");
                    assert!(finding.message.contains(&format!("reason `{}`", reason.name())));
                }
                None => assert_ne!(finding.code, "unsupported-boundary"),
            }
            assert_eq!(finding.diagnostic().code, finding.code);
        }
    }
}
