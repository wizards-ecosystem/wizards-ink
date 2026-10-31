#[path = "tests/answers.rs"]
mod answers;
#[path = "tests/catalogue.rs"]
mod catalogue;
#[path = "tests/limits.rs"]
mod limits;
#[path = "tests/service.rs"]
mod service;

use super::*;

use serde_json::json;
use wizc::compiler_control::CompilerProfile;

pub(super) fn open(service: &mut Service, file: &Path) {
    service
        .call("open", &json!({ "file": file.to_string_lossy() }))
        .expect("program opens");
}
