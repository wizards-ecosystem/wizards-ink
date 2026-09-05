#![cfg(all(feature = "stack-profile", not(target_family = "wasm")))]

#[path = "support/stack_acceptance.rs"]
mod acceptance;

#[test]
fn public_compiler_calls_complete_on_an_ordinary_spawned_thread() {
    std::thread::spawn(|| {
        let reports = acceptance::exercise();
        assert_eq!(reports.len(), 5);
    })
    .join()
    .expect("ordinary compiler caller");
}
