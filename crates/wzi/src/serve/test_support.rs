pub(crate) const PROGRAM: &str = "fn double(n: Int) -> Int {\n    n * 2\n}\n\nfn main() uses io {\n    let total = double(21)\n    print(\"{total}\")\n}\n";

pub(crate) fn scratch(name: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("wzi-frontend-tests-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch directory");
    let path = dir.join(name);
    std::fs::write(&path, source).expect("scratch file");
    path.to_string_lossy().replace('\\', "/")
}
