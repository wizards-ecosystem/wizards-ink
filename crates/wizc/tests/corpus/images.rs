use super::*;

/// The image of one run program, or of a project loaded from `root`.
fn image_of(case: &Case, root: Option<&Path>) -> Result<Vec<u8>, String> {
    image::encode(&built_of(case, root)?.program).map_err(|error| error.to_string())
}

/// Two compilations of a program, the second of a project from another checkout, give one image.
fn one_image(case: &Case) -> Option<String> {
    // A project that is refused before it loads holds its refusal in the run test and has no image.
    if case
        .project
        .as_deref()
        .is_some_and(|root| project::load_project(root).is_err())
    {
        return None;
    }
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
        .filter(|case| case.mode == Mode::Run)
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
