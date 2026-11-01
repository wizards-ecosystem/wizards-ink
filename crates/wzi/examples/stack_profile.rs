#[path = "../tests/support/stack_acceptance.rs"]
mod acceptance;
#[path = "../src/compiler/admission.rs"]
mod compiler;

use wizc::stack_profile::{document, require_default_stack_environment};

use client::{lsp, mcp, queries, serve, wire};

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync + 'static>> {
    require_default_stack_environment()?;
    let main = acceptance::exercise();
    let spawned = std::thread::spawn(acceptance::exercise)
        .join()
        .expect("ordinary protocol caller");
    let output = std::env::args_os()
        .nth(1)
        .ok_or("expected JSON output path")?;
    document::write(output.as_ref(), &main, &spawned)
}

#[test]
fn protocols_answer_on_an_ordinary_spawned_thread() {
    std::thread::spawn(|| assert_eq!(acceptance::exercise().len(), 15))
        .join()
        .expect("ordinary protocol caller");
}

#[path = "../src"]
mod client {
    pub(super) mod lsp;
    pub(super) mod mcp;
    pub(super) mod queries;
    pub(super) mod serve;
    pub(super) mod wire;
}
