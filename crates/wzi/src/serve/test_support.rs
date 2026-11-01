use serde_json::{Value, json};

pub(crate) const PROGRAM: &str = "fn double(n: Int) -> Int {\n    n * 2\n}\n\nfn main() uses io {\n    let total = double(21)\n    print(\"{total}\")\n}\n";

pub(crate) const CALLABLE_TARGETS: &str = include_str!(
    "../../../wizc/tests/fixtures/embedded/programs/queries/g053_callable_targets.wzi"
);

pub(crate) fn scratch(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("wzi-frontend-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch directory");
    let path = dir.join(name);
    std::fs::write(&path, source).expect("scratch file");
    path.to_string_lossy().replace('\\', "/")
}

pub(crate) fn callable_cases() -> Vec<(String, bool, bool)> {
    callable_cases_for(CALLABLE_TARGETS)
}

pub(super) fn callable_cases_for(base: &str) -> Vec<(String, bool, bool)> {
    let unchanged = base.replacen("    1", "    2", 1);
    let growth = base.replacen("    1", "    print(\"answering\")\n    1", 1);
    let ceiling = base
        .replacen("pub fn answer()", "pub effect audit\n\npub fn answer()", 1)
        .replacen("uses io", "uses audit, io", 1);
    vec![
        (base.to_string(), false, false),
        (unchanged, false, false),
        (growth, true, false),
        (base.to_string(), false, false),
        (ceiling, false, true),
    ]
}

pub(crate) fn callable_position(source: &str, needle: &str) -> (u32, u32) {
    let offset = source.rfind(needle).expect("query marker");
    let head = &source[..offset];
    (
        head.bytes().filter(|byte| *byte == b'\n').count() as u32,
        head.rsplit('\n').next().unwrap().encode_utf16().count() as u32,
    )
}

pub(crate) fn assert_callable_facts(facts: &Value, inferred: bool, expanded: bool) {
    assert_eq!(
        facts["inferred"],
        if inferred { json!(["io"]) } else { json!([]) }
    );
    assert_eq!(
        facts["declared"],
        if expanded {
            json!(["audit", "io"])
        } else {
            json!(["io"])
        }
    );
    assert_eq!(
        facts["behavior"],
        if inferred {
            json!(["state"])
        } else {
            json!([])
        }
    );
    assert_eq!(facts["unknown"], json!(false));
    assert_eq!(
        facts["reserved"],
        if expanded {
            json!(["audit", "io"])
        } else if inferred {
            json!([])
        } else {
            json!(["io"])
        }
    );
    assert_eq!(
        facts["origins"],
        if inferred {
            json!([{ "module": "std", "effect": "io", "provenance": "ambient" }])
        } else {
            json!([])
        }
    );
    assert_eq!(facts["forwards"], json!([]));
    assert_eq!(facts["cleanup_forwards"], json!([]));
}
