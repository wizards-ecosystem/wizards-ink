#[path = "../tests/support/stack_acceptance.rs"]
mod acceptance;

use wizc::stack_profile::{document, require_default_stack_environment};

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync + 'static>> {
    require_default_stack_environment()?;
    let main = acceptance::exercise();
    let spawned = std::thread::spawn(acceptance::exercise)
        .join()
        .expect("ordinary compiler caller");
    let output = std::env::args_os()
        .nth(1)
        .ok_or("expected JSON output path")?;
    document::write(output.as_ref(), &main, &spawned)
}
