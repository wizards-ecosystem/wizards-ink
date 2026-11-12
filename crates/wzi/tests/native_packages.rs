//! Native packages, driven the way a person drives them: a binding generated from its description, a library built by a declared `cc`,
//! the digest in `wzi.lock`, and the policy keys that bound a graph holding a `trusted-native` package.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const ROOT: &str = "fn main() uses io {\n    print(\"native\")\n}\n";

struct World {
    parent: PathBuf,
    app: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.parent);
    }
}

fn wzi(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wzi"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("the toolchain runs")
}

fn text(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

fn succeeds(output: &Output) -> String {
    assert!(output.status.success(), "{}", text(output));
    text(output)
}

fn fails_with(output: &Output, code: &str) -> String {
    let shown = text(output);
    assert!(!output.status.success(), "{shown}");
    assert!(shown.contains(code), "{shown}");
    shown
}

fn lock(world: &World) -> String {
    std::fs::read_to_string(world.app.join("wzi.lock")).expect("lock")
}

fn new_world(label: &str) -> World {
    let parent =
        std::env::temp_dir().join(format!("wizzy-wzi-native-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    std::fs::create_dir_all(parent.join("registry")).expect("registry");
    let app = parent.join("app");
    std::fs::create_dir_all(app.join("src")).expect("app");
    std::fs::write(app.join("src/main.wzi"), ROOT).expect("main");
    World { parent, app }
}

fn write(world: &World, path: &str, body: &str) {
    let file = world.app.join(path);
    std::fs::create_dir_all(file.parent().expect("a parent")).expect("directory");
    std::fs::write(file, body).expect("file");
}

#[cfg(target_os = "linux")]
mod built {
    use super::*;

    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).expect("directory");
        for entry in std::fs::read_dir(from).expect("readable").flatten() {
            let target = to.join(entry.file_name());
            if entry.path().is_dir() {
                copy(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).expect("copied");
            }
        }
    }

    fn entries(dir: &Path) -> usize {
        std::fs::read_dir(dir).map_or(0, Iterator::count)
    }

    const ZSTD_ERRORS: &str = "pub enum ZstdError {\n    DstTooSmall\n    Other(Int)\n}\n\npub fn from_code(code: Int64) -> ZstdError {\n    if code == -70 { DstTooSmall } else { Other(code) }\n}\n";
    const SQLITE_ERRORS: &str = "pub enum SqliteError {\n    Failed(Int)\n}\n\npub fn from_code(code: Int64) -> SqliteError {\n    Failed(code)\n}\n";

    const ZSTD_CONTRACT: &str = r#"{
  "binding": "zstd", "library": "libzstd", "imports": ["zstd_errors", "zstd_errors.ZstdError"],
  "trust": "trusted-native", "affinity": "any", "twin": "none", "error": "ZstdError",
  "functions": [
    {"signature": "compress(dst: inout Bytes, src: read Bytes, level: Int32) -> Result<Int, ZstdError>",
     "symbol": "ZSTD_compress", "returns": "size-or-error", "blocking": "bounded", "callbacks": "none", "cleanup": "none"},
    {"signature": "decompress(dst: inout Bytes, src: read Bytes) -> Result<Int, ZstdError>",
     "symbol": "ZSTD_decompress", "returns": "size-or-error", "blocking": "bounded", "callbacks": "none", "cleanup": "none"}
  ]
}"#;

    const SQLITE_CONTRACT: &str = r#"{
  "binding": "sqlite", "library": "libwzk_sqlite", "imports": ["sqlite_errors", "sqlite_errors.SqliteError"],
  "trust": "trusted-native", "affinity": "any", "twin": "none", "error": "SqliteError",
  "resources": [{"name": "Db", "cleanup": "sqlite3_close_v2"}],
  "functions": [
    {"signature": "version() -> Int32", "symbol": "sqlite3_libversion_number", "returns": "value",
     "blocking": "none", "callbacks": "none", "cleanup": "none"},
    {"signature": "open(path: read String) -> Option<Db>", "symbol": "wzk_open", "returns": "nullable-handle",
     "blocking": "bounded", "callbacks": "none", "cleanup": "none"},
    {"signature": "run(db: read Db, sql: read String) -> Result<(), SqliteError>", "symbol": "wzk_exec", "returns": "status",
     "blocking": "bounded", "callbacks": "none", "cleanup": "none"},
    {"signature": "rows(db: read Db, sql: read String, on_row: fn(Int) -> Int uses io) -> Result<(), SqliteError>",
     "symbol": "wzk_query_int", "returns": "status", "blocking": "bounded", "callbacks": "on_row via 3 abort 1", "cleanup": "none"}
  ]
}"#;

    const ZSTD_BUILD: &str = r#"{
  "output": "native/libzstd.so",
  "sources": ["native/zstd/lib/common", "native/zstd/lib/compress", "native/zstd/lib/decompress"],
  "flags": ["-O2", "-DZSTD_DISABLE_ASM", "-DXXH_NAMESPACE=ZSTD_", "-Inative/zstd/lib/common", "-Inative/zstd/lib/compress", "-Inative/zstd/lib/decompress", "-Inative/zstd/lib"]
}"#;

    const SQLITE_BUILD: &str = r#"{
  "output": "native/libwzk_sqlite.so",
  "sources": ["native/sqlite"],
  "flags": ["-O1", "-DSQLITE_THREADSAFE=0", "-DSQLITE_OMIT_LOAD_EXTENSION", "-Inative/sqlite"]
}"#;

    const USES: &str = r#"import zstd_binding
import sqlite_binding

fn zeroes(n: Int) -> Bytes {
    var region = Bytes()
    var at = 0
    while at < n {
        region.push(0)
        at += 1
    }
    region
}

fn main() uses io {
    var text = ""
    var at = 0
    while at < 200 {
        text = "{text}wizzy "
        at += 1
    }
    let body = text.encode_utf8()
    var packed = zeroes(body.len())
    match zstd_binding.zstd.compress(&packed, body, 3) {
        Ok(size) => {
            var back = zeroes(body.len())
            match zstd_binding.zstd.decompress(&back, packed[0..size]) {
                Ok(count) => print("zstd {size < body.len()} {count == body.len()} {back == body}")
                Err(error) => print("decompress {error}")
            }
        }
        Err(error) => print("compress {error}")
    }
    match sqlite_binding.sqlite.open(":memory:") {
        Some(db) => {
            print("{sqlite_binding.sqlite.run(db, "create table t(x integer)")}")
            print("{sqlite_binding.sqlite.run(db, "insert into t values (3), (1), (2)")}")
            let result = sqlite_binding.sqlite.rows(db, "select x from t order by x", fn(value: Int) -> Int {
                print("row {value}")
                0
            })
            print("{result}")
            db.close()
        }
        None => print("no database")
    }
}
"#;

    fn source_files(from: &str, to: &Path) {
        copy(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wizc/tests/fixtures/native")
                .join(from),
            to,
        );
    }

    fn inputs(patterns: &[&str]) -> String {
        patterns
            .iter()
            .map(|pattern| format!("\"{pattern}\""))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn zstd_inputs() -> String {
        let mut patterns = vec!["native/zstd.build.json", "native/zstd/lib/*.h"];
        for part in ["common", "compress", "decompress"] {
            patterns.push(match part {
                "common" => "native/zstd/lib/common/*.c",
                "compress" => "native/zstd/lib/compress/*.c",
                _ => "native/zstd/lib/decompress/*.c",
            });
            patterns.push(match part {
                "common" => "native/zstd/lib/common/*.h",
                "compress" => "native/zstd/lib/compress/*.h",
                _ => "native/zstd/lib/decompress/*.h",
            });
        }
        inputs(&patterns)
    }

    fn with_plugins(world: &World, plugins: &[&str], steps: &str) {
        use std::fmt::Write as _;
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/v0.3/packages");
        let mut dependencies = String::new();
        for plugin in plugins {
            copy(&examples.join(plugin), &world.parent.join(plugin));
            writeln!(dependencies, "{plugin} = {{ path = \"../{plugin}\" }}").unwrap();
        }
        write(
            world,
            "wzi.toml",
            &format!(
                "[package]
name = \"native_app\"
version = \"0.1.0\"

[dependencies]
{dependencies}{steps}"
            ),
        );
    }

    fn full_world(label: &str) -> World {
        let world = new_world(label);
        with_plugins(
            &world,
            &["wizzy_binding", "wizzy_native_build"],
            &format!(
                r#"
[build.bindings]
plugin = "wizzy_binding"
inputs = ["native/zstd.json", "native/sqlite.json"]
outputs = ["src/sqlite_binding.wzi", "src/zstd_binding.wzi"]

[build.zstd]
plugin = "wizzy_native_build"
inputs = [{zstd}]
outputs = ["native/libzstd.so"]
libraries = {{ libzstd = "native/libzstd.so" }}

[build.sqlite]
plugin = "wizzy_native_build"
inputs = ["native/sqlite.build.json", "native/sqlite/*.c", "native/sqlite/*.h"]
outputs = ["native/libwzk_sqlite.so"]
libraries = {{ libwzk_sqlite = "native/libwzk_sqlite.so" }}
"#,
                zstd = zstd_inputs()
            ),
        );
        write(&world, "native/zstd.json", ZSTD_CONTRACT);
        write(&world, "native/sqlite.json", SQLITE_CONTRACT);
        write(&world, "native/zstd.build.json", ZSTD_BUILD);
        write(&world, "native/sqlite.build.json", SQLITE_BUILD);
        write(&world, "src/zstd_errors.wzi", ZSTD_ERRORS);
        write(&world, "src/sqlite_errors.wzi", SQLITE_ERRORS);
        source_files("zstd", &world.app.join("native/zstd"));
        source_files("sqlite", &world.app.join("native/sqlite"));
        world
    }

    #[test]
    fn zstd_and_sqlite_are_generated_built_locked_and_loaded_by_run() {
        let world = full_world("full");
        succeeds(&wzi(&world.app, &["update"]));
        fails_with(&wzi(&world.app, &["run"]), "missing-trust");

        let trusted = succeeds(&wzi(&world.app, &["audit", "--trust"]));
        assert!(trusted.contains("trusted zstd"), "{trusted}");
        assert!(trusted.contains("warning[unconfined-tool]"), "{trusted}");
        let held = lock(&world);
        for library in ["libzstd", "libwzk_sqlite"] {
            assert!(held.contains(&format!("library = \"{library}\"")), "{held}");
        }
        assert!(
            held.contains("cc:"),
            "the compiler is pinned by sha256: {held}"
        );
        let binding =
            std::fs::read_to_string(world.app.join("src/zstd_binding.wzi")).expect("binding");
        assert!(
            binding.contains("pub binding zstd from \"libzstd\""),
            "{binding}"
        );
        assert!(world.app.join("native/libzstd.so").is_file());

        write(&world, "src/main.wzi", USES);
        let ran = succeeds(&wzi(&world.app, &["run"]));
        assert_eq!(
            ran.lines().collect::<Vec<_>>(),
            [
                "zstd true true true",
                "Ok(())",
                "Ok(())",
                "row 1",
                "row 2",
                "row 3",
                "Ok(())"
            ],
            "{ran}"
        );

        let again = succeeds(&wzi(&world.app, &["audit", "--trust"]));
        assert_eq!(again.matches("from the build cache").count(), 3, "{again}");

        let library = world.app.join("native/libzstd.so");
        let mut bytes = std::fs::read(&library).expect("library");
        bytes.push(0);
        std::fs::write(&library, bytes).expect("tamper");
        fails_with(&wzi(&world.app, &["run"]), "missing-trust");
    }

    const CLOCK_PLUGIN: &str = r#"import std.fs
import std.process

fn stamp(runner: process.Runner) -> Result<String, String> uses process {
    let command = process.Command(
        exe: "date",
        argv: ["date", "+%s%N"],
        cwd: ".",
        env: [("LANG", "C")],
        stdin: process.Stdio.Null,
        stdout: process.Stdio.Piped,
        stderr: process.Stdio.Null
    )
    var child = match process.spawn(runner, command) {
        Ok(child) => child
        Err(error) => return Err("cannot start date: {error}")
    }
    var text = ""
    match process.take_stdout(&child) {
        Some(pipe) => {
            var stdout = pipe
            loop {
                match process.read(&stdout, 4096) {
                    Ok(chunk) => {
                        if chunk.len() == 0 {
                            break
                        }
                        match chunk.decode_utf8() {
                            Ok(part) => {
                                text = "{text}{part}"
                            }
                            Err(_) => return Err("date wrote bytes that are not UTF-8")
                        }
                    }
                    Err(error) => return Err("cannot read date: {error}")
                }
            }
            close(stdout)
        }
        None => {}
    }
    match process.wait(child) {
        Ok(process.Status.Exited(0)) => Ok(text)
        Ok(status) => Err("date ended with {status}")
        Err(error) => Err("cannot wait for date: {error}")
    }
}

pub fn main(caps: Caps) -> Result<(), String> uses fs, process {
    let work = match fs.read_write(caps, ".") {
        Ok(dir) => dir
        Err(error) => return Err("cannot open the staging directory: {error}")
    }
    let text = try stamp(process.runner(caps))
    match work.write_text("out.txt", text) {
        Ok(_) => Ok(())
        Err(error) => Err("cannot write out.txt: {error}")
    }
}
"#;

    #[test]
    fn a_reproducible_plugin_whose_tool_output_differs_between_runs_is_refused() {
        let world = new_world("clock");
        let plugin = world.parent.join("clock_plugin");
        std::fs::create_dir_all(plugin.join("src")).expect("plugin");
        std::fs::write(
            plugin.join("wzi.toml"),
            "[package]
name = \"clock_plugin\"
version = \"0.1.0\"

[plugin]
entry = \"main\"
reads = \"inputs\"
writes = \"outputs\"
environment = []
tools = [\"date\"]
network = false
native_compiler = false
determinism = \"reproducible\"
",
        )
        .expect("plugin file");
        std::fs::write(plugin.join("src/main.wzi"), CLOCK_PLUGIN).expect("plugin source");
        write(
            &world,
            "wzi.toml",
            "[package]
name = \"native_app\"
version = \"0.1.0\"

[dependencies]
clock_plugin = { path = \"../clock_plugin\" }

[build.clock]
plugin = \"clock_plugin\"
inputs = [\"seed.txt\"]
outputs = [\"out.txt\"]
",
        );
        write(
            &world, "seed.txt", "seed
",
        );
        succeeds(&wzi(&world.app, &["update"]));
        fails_with(
            &wzi(&world.app, &["audit", "--trust"]),
            "nonreproducible-plugin",
        );
        assert!(!world.app.join("out.txt").exists());
        assert_eq!(entries(&world.app.join(".wzi/cache/build")), 0);
        assert!(!lock(&world).contains("[[trust]]"));
    }

    #[test]
    fn a_compiler_that_fails_stops_the_step_and_leaves_no_library() {
        let world = new_world("failing");
        with_plugins(
            &world,
            &["wizzy_native_build"],
            r#"
[build.tiny]
plugin = "wizzy_native_build"
inputs = ["native/tiny.build.json", "native/tiny/*.c"]
outputs = ["native/libtiny.so"]
libraries = { libtiny = "native/libtiny.so" }
"#,
        );
        write(
            &world,
            "native/tiny.build.json",
            r#"{"output": "native/libtiny.so", "sources": ["native/tiny"], "flags": ["-O1"]}"#,
        );
        write(
            &world,
            "native/tiny/tiny.c",
            "int tiny_add(int a, int b) { return a + b; }\n",
        );
        succeeds(&wzi(&world.app, &["update"]));
        let built = succeeds(&wzi(&world.app, &["audit", "--trust"]));
        assert!(built.contains("trusted tiny"), "{built}");
        assert!(lock(&world).contains("library = \"libtiny\""));

        write(
            &world,
            "native/tiny/tiny.c",
            "int tiny_add(int a, int b) { return a +; }\n",
        );
        let before = lock(&world);
        let shown = fails_with(&wzi(&world.app, &["audit", "--trust"]), "plugin-failed");
        assert!(shown.contains("cc ended with"), "{shown}");
        assert_eq!(lock(&world), before);
        assert_eq!(entries(&world.app.join(".wzi/cache/build")), 1);
        assert_eq!(entries(&world.app.join(".wzi/stage")), 0);
    }
}

mod policy {
    use super::*;

    const KIT_ERRORS: &str = "pub enum KitError {\n    Failed\n}\n\npub fn from_code(code: Int64) -> KitError {\n    Failed\n}\n";

    fn kit_binding(library: &str) -> String {
        format!(
            "import kit_errors\nimport kit_errors.KitError\n\npub binding kit from \"{library}\" {{\n    abi c\n    trust trusted-native\n    affinity any\n    twin none\n    error KitError\n\n    fn version() -> Int32\n        symbol \"kit_version\"\n        returns value\n        blocking none\n        callbacks none\n        reentrancy none\n        cleanup none\n}}\n"
        )
    }

    fn publish(world: &World, name: &str, version: &str, library: &str, extra: Option<&str>) {
        let dir = world.parent.join(format!("source-{name}-{version}"));
        std::fs::create_dir_all(dir.join("src")).expect("source");
        std::fs::write(
            dir.join("wzi.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\n"),
        )
        .expect("package file");
        std::fs::write(dir.join("src/kit_binding.wzi"), kit_binding(library)).expect("binding");
        std::fs::write(dir.join("src/kit_errors.wzi"), KIT_ERRORS).expect("errors");
        if let Some(prebuilt) = extra {
            std::fs::write(dir.join("src").join(prebuilt), [0x7f, b'E', b'L', b'F'])
                .expect("library");
        }
        let registry = world.parent.join("registry");
        succeeds(&wzi(
            &dir,
            &["publish", "--registry", registry.to_str().expect("utf-8")],
        ));
    }

    fn configure(world: &World, policy: &str) {
        write(
            world,
            "wzi.toml",
            &format!(
                "[package]\nname = \"native_app\"\nversion = \"0.1.0\"\n\n[registries]\nmain = {{ path = \"../registry\" }}\n\n[policy]\n{policy}"
            ),
        );
        let _ = std::fs::remove_file(world.app.join("wzi.lock"));
    }

    #[test]
    fn a_binding_package_is_fact_three_and_max_evidence_bounds_it() {
        let world = new_world("evidence");
        publish(&world, "kit", "1.0.0", "libkit", None);

        configure(&world, "max_evidence = \"component-enforced\"\n");
        let refused = fails_with(
            &wzi(&world.app, &["add", "kit", "--non-interactive"]),
            "evidence-exceeds-policy",
        );
        assert!(
            refused.contains("trusted-native binding kit libkit"),
            "{refused}"
        );
        assert!(!world.app.join("wzi.lock").exists());

        configure(&world, "max_evidence = \"trusted-native\"\n");
        succeeds(&wzi(&world.app, &["add", "kit", "--non-interactive"]));
        assert!(
            lock(&world).contains("native = [\"trusted-native binding kit libkit\"]"),
            "{}",
            lock(&world)
        );
    }

    #[test]
    fn a_new_library_under_the_same_class_is_a_native_change_the_diff_shows() {
        let world = new_world("swapped");
        publish(&world, "kit", "1.0.0", "libkit", None);
        configure(&world, "");
        succeeds(&wzi(&world.app, &["add", "kit", "--non-interactive"]));
        publish(&world, "kit", "1.1.0", "libother", None);
        let shown = succeeds(&wzi(&world.app, &["update", "kit", "--non-interactive"]));
        assert!(shown.contains("kit 1.1.0 (was 1.0.0)"), "{shown}");
        assert!(
            shown.contains("trusted-native binding kit libother"),
            "{shown}"
        );
        assert!(
            shown.contains("trusted-native binding kit libkit"),
            "{shown}"
        );
    }

    #[test]
    fn build_from_source_refuses_a_package_that_ships_a_prebuilt_library() {
        let world = new_world("source");
        publish(&world, "kit", "1.0.0", "libkit", None);
        publish(&world, "kitbin", "1.0.0", "libkit", Some("libkit.so"));
        configure(&world, "build_from_source = true\n");
        succeeds(&wzi(&world.app, &["add", "kit", "--non-interactive"]));
        let refused = fails_with(
            &wzi(&world.app, &["add", "kitbin", "--non-interactive"]),
            "prebuilt-artifact",
        );
        assert!(refused.contains("src/libkit.so"), "{refused}");
    }
}
