use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const SCOPE: &str = "This copy tracks the repository head; `wzi --version` names its toolchain.";

fn main() {
    let root = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets the manifest directory"),
    )
    .join("skill");
    println!("cargo::rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    collect(&root, "", &mut files);
    files.sort();
    let language = std::fs::read_to_string(root.join("references/language.md"))
        .expect("the skill has references/language.md");
    assert!(
        language.contains(SCOPE),
        "references/language.md has no release scope marker; regenerate it with scripts/generate_agent_reference.mjs"
    );
    let mut table = format!(
        "pub(crate) const SCOPE: &str = {SCOPE:?};\npub(crate) const FILES: &[(&str, &str)] = &[\n"
    );
    for (name, path) in &files {
        writeln!(table, "    ({name:?}, include_str!({:?})),", path.display())
            .expect("a String takes any text");
    }
    table.push_str("];\n");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets the output directory"));
    std::fs::write(out.join("skill.rs"), table).expect("the output directory is writable");
}

fn collect(directory: &Path, prefix: &str, files: &mut Vec<(String, PathBuf)>) {
    for entry in std::fs::read_dir(directory).expect("the skill directory is readable") {
        let entry = entry.expect("the skill directory is readable");
        let name = entry
            .file_name()
            .into_string()
            .expect("skill file names are UTF-8");
        let relative = format!("{prefix}{name}");
        let kind = entry.file_type().expect("the skill directory is readable");
        if kind.is_dir() {
            collect(&entry.path(), &format!("{relative}/"), files);
        } else {
            assert!(kind.is_file(), "skill/{relative} is not a regular file");
            files.push((relative, entry.path()));
        }
    }
}
