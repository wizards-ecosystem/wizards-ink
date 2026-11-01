pub fn write(
    output: &std::path::Path,
    main: &[super::Report],
    spawned: &[super::Report],
) -> Result<(), Box<dyn std::error::Error + Send + Sync + 'static>> {
    let document = serde_json::json!({
        "schema_version": 1,
        "metric": super::METRIC,
        "limitations": super::LIMITATIONS,
        "rustc": std::env::var("WIZZY_PROFILE_RUSTC").unwrap_or_default(),
        "commit": std::env::var("WIZZY_PROFILE_COMMIT").unwrap_or_default(),
        "cargo_profile": if cfg!(debug_assertions) { "dev" } else { "release" },
        "calibration": {
            "method": "Two fixed nested calls keep 256-byte local buffers live across sampling. The buffers are optimization hints, not a guaranteed frame-size increment.",
            "sites": ["calibration.baseline", "calibration.nested"],
            "included_in_overall_maximum": true,
        },
        "rust_min_stack_present": std::env::var_os("RUST_MIN_STACK").is_some(),
        "runs": [
            { "thread_kind": "executable_main", "reports": main },
            { "thread_kind": "default_spawned", "reports": spawned },
        ],
    });
    std::fs::write(output, serde_json::to_vec_pretty(&document)?)?;
    Ok(())
}
