use super::*;

/// The image of one run program, or of a project loaded from `root`.
fn image_of(case: &Case, root: Option<&Path>) -> Result<Vec<u8>, String> {
    image::encode(&built_of(case, root)?.program).map_err(|error| error.to_string())
}

/// Two compilations of a program, the second of a project from another checkout, give one image.
fn one_image(case: &Case) -> Option<String> {
    let first = image_of(case, case.project.as_deref());
    let second = match &case.project {
        Some(root) => {
            let checkout = std::env::temp_dir()
                .join(format!("wizzy-checkout-{}", std::process::id()))
                .join(case.label.replace('/', "-"));
            let _ = std::fs::remove_dir_all(&checkout);
            copy_tree(root, &checkout);
            let image = image_of(case, Some(&checkout));
            let _ = std::fs::remove_dir_all(&checkout);
            image
        }
        None => image_of(case, None),
    };
    match (first, second) {
        (Ok(first), Ok(second)) if first == second => None,
        (Ok(_), Ok(_)) => Some(format!(
            "{}: two compilations give different images",
            case.label
        )),
        (Err(error), _) | (_, Err(error)) => Some(format!("{}: {error}", case.label)),
    }
}

fn images_are_deterministic(sample: usize) {
    let failures: Vec<String> = cases()
        .iter()
        .filter(|case| runs(case))
        .enumerate()
        .filter(|(index, case)| index % sample == 0 || case.project.is_some())
        .filter_map(|(_, case)| one_image(case))
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_sample_of_programs_compiles_to_one_image() {
    images_are_deterministic(32);
}

#[test]
#[ignore = "every program, run by the nightly soak"]
fn every_program_compiles_to_one_image() {
    images_are_deterministic(1);
}

/// A corpus program compiled by stage 0, read under `file` when given.
fn compiled(path: &str, file: Option<&str>) -> Built {
    let path = repo().join(path);
    let mut case = program_case(
        &path,
        Some(Mode::Check),
        Golden::Beside(path.with_extension("")),
        Vec::new(),
    );
    if let Some(file) = file {
        case.file = file.to_string();
    }
    built_of(&case, None).expect("the program compiles")
}

#[test]
fn an_image_is_refused_for_a_source_it_was_not_compiled_from() {
    let binding = compiled(
        "crates/wizc/tests/programs/core/a_binding_with_no_twin_is_refused_under_simulation.wzi",
        None,
    );
    let component = compiled(
        "crates/wizc/tests/programs/core/a_component_with_no_lock_is_refused_at_instantiate.wzi",
        None,
    );
    let hello = compiled("examples/v0.1/hello.wzi", None);
    let quiet = compiled(
        "crates/wizc/tests/programs/core/overloads_declared_after_main_check_through_an_archive.wzi",
        None,
    );
    let library = compiled("evals/leetcode/problems/lc0001_two_sum.wzi", None);
    let moved = compiled("examples/v0.1/hello.wzi", Some("moved.wzi"));
    for (from, presented, refused) in [
        (&binding, &binding, None),
        (&component, &component, None),
        (&hello, &hello, None),
        (&quiet, &quiet, None),
        (&binding, &component, Some("binding declarations")),
        (&component, &hello, Some("component declarations")),
        (&hello, &quiet, Some("entry effects")),
        (&quiet, &library, Some("entry")),
        (&hello, &moved, Some("module locations")),
    ] {
        let bytes = image::encode(&from.program).expect("stage 0 encodes its program");
        let units: Vec<_> = presented
            .modules
            .iter()
            .map(|module| module.unit())
            .collect();
        assert_eq!(
            vm::decode_for(&bytes, &presented.checked, &units).err(),
            refused.map(vm::CheckedImageError::Mismatch),
        );
    }
}
