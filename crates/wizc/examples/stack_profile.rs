#[path = "../tests/support/stack_acceptance.rs"]
mod acceptance;

use wizc::stack_profile::document;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    document::require_default_stack_environment()?;
    let main = acceptance::exercise();
    let spawned = std::thread::spawn(acceptance::exercise)
        .join()
        .expect("ordinary compiler caller");
    document::write(main, spawned)
}
