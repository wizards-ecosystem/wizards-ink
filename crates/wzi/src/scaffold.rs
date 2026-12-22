use std::path::{Path, PathBuf};
use std::process::ExitCode;

use wizhost::transaction::scaffold::{self, File};

use super::{Failure, Format, fail};
use wizhost::console::{self, outln};

// The name is both a directory and an identifier, so it is checked before anything is written.
fn project_name(name: &str) -> Result<(), Failure> {
    let refuse = |why: &str| {
        Err(Failure::Message {
            code: "bad-project-name",
            message: format!(
                "`{name}` is not a project name: {why}. A project name is a Wizzy \
                 identifier: a letter, then letters, digits or `_`."
            ),
        })
    };
    wizc::package::valid_name(name).or_else(refuse)
}

pub(super) fn new_project(name: &str) -> ExitCode {
    if let Err(failure) = project_name(name) {
        return fail(Format::Human, failure);
    }
    let main = "pub fn greeting() -> String {\n    \"Hello, Wizzy!\"\n}\n\nfn main() uses io {\n    print(greeting())\n}\n";
    let test = "import main\n\ntest \"the greeting names the language\" {\n    assert main.greeting() == \"Hello, Wizzy!\"\n}\n";
    let agents = "# Wizzy project\n\n\
- Read `wzi skill show` before writing Wizzy. Run `wzi query --help` to ask the compiler about saved source.\n\
- After each change run `wzi fmt`, `wzi check --deny-warnings` and `wzi test`; repeat until the last two pass.\n\
- Never broaden a program's authority (`uses` clauses, `--allow`) without the user's approval.\n";
    let package_file = format!(
        "[package]
name = \"{name}\"
version = \"0.1.0\"
level = \"{}\"
toolchain = \"{}\"
",
        wizc::level::Level::CURRENT,
        wizc::package::toolchain_release()
    );
    let files = [
        ("wzi.toml", package_file.as_str()),
        ("src/main.wzi", main),
        ("tests/main_test.wzi", test),
        ("AGENTS.md", agents),
    ]
    .map(|(path, text)| File {
        path: PathBuf::from(path),
        contents: text.as_bytes().to_vec(),
    });
    match scaffold::project(Path::new(name), &files) {
        Ok(()) => console::exit(outln!("created {name}/"), ExitCode::SUCCESS),
        Err(failure) => fail(Format::Human, failure),
    }
}
