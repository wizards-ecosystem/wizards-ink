#[path = "../tests/support/stack_acceptance.rs"]
mod acceptance;
#[path = "../src/compiler/admission.rs"]
mod compiler;
#[path = "../src"]
mod client {
    pub(super) mod lsp;
    pub(super) mod mcp;
    pub(super) mod queries;
    pub(super) mod serve;
    pub(super) mod wire;
}

use client::{lsp, mcp, queries, serve, wire};
use wizc::stack_profile::document;

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync + 'static>> {
    document::require_default_stack_environment()?;
    let main = acceptance::exercise();
    let spawned = std::thread::spawn(acceptance::exercise)
        .join()
        .expect("ordinary protocol caller");
    document::write(main, spawned)
}

#[test]
fn protocols_answer_on_an_ordinary_spawned_thread() {
    std::thread::spawn(|| assert_eq!(acceptance::exercise().len(), 15))
        .join()
        .expect("ordinary protocol caller");
}
