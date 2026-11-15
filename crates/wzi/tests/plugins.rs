//! Build plugins, driven the way a person drives them: a step in the consumer, a plugin package, `wzi audit --trust`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const OUTPUT: &str = "src/records.wzi";
const ORDERS: &str = r#"{"record": "Order", "fields": [{"name": "id", "type": "Int"}, {"name": "customer", "type": "String"}]}"#;
const LINES: &str = r#"{"record": "Line", "fields": [{"name": "sku", "type": "String"}, {"name": "count", "type": "Int"}]}"#;
const GENERATED: &str = "pub struct Line {\n    sku: String\n    count: Int\n}\n\npub struct Order {\n    id: Int\n    customer: String\n}\n";
const ROOT: &str = "fn main() uses io {\n    print(\"inventory\")\n}\n";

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

fn app_file(extra: &str) -> String {
    format!(
        "[package]\nname = \"inventory\"\nversion = \"0.3.0\"\n\n[dependencies]\nwizzy_schema = {{ path = \"../wizzy_schema\" }}\n\n[build.schema]\nplugin = \"wizzy_schema\"\ninputs = [\"schema/*.json\"]\noutputs = [\"{OUTPUT}\"]\n{extra}"
    )
}

fn world(label: &str) -> World {
    let parent =
        std::env::temp_dir().join(format!("wizzy-wzi-plugins-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    let app = parent.join("app");
    std::fs::create_dir_all(app.join("src")).expect("src");
    std::fs::create_dir_all(app.join("schema")).expect("schema");
    std::fs::write(app.join("wzi.toml"), app_file("")).expect("package file");
    std::fs::write(app.join("src/main.wzi"), ROOT).expect("main");
    std::fs::write(app.join("schema/orders.json"), ORDERS).expect("orders");
    std::fs::write(app.join("schema/lines.json"), LINES).expect("lines");
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/v0.3/packages");
    copy(&examples.join("wizzy_schema"), &parent.join("wizzy_schema"));
    World { parent, app }
}

fn locked(world: &World) {
    let updated = wzi(&world.app, &["update"]);
    assert!(updated.status.success(), "{}", text(&updated));
}

fn entries(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, Iterator::count)
}

fn set_plugin(world: &World, imports: &str, uses: &str, body: &str) {
    let main = format!(
        "import std.fs
{imports}
fn write_records(work: fs.Dir) uses fs.write {{
    let _ = work.write_text(\"{OUTPUT}\", \"generated\\n\")
}}

pub fn main(caps: Caps) -> Result<(), String> uses {uses} {{
    let work = fs.read_write(caps, \".\").unwrap()
{body}
}}
"
    );
    std::fs::write(world.parent.join("wizzy_schema/src/main.wzi"), main).expect("plugin");
}

fn leaves_nothing(world: &World) {
    assert_eq!(entries(&world.app.join(".wzi/cache/build")), 0);
    assert_eq!(entries(&world.app.join(".wzi/stage")), 0);
    assert!(!world.app.join(OUTPUT).exists());
    assert!(!lock(world).contains("[[trust]]"), "{}", lock(world));
}

fn lock(world: &World) -> String {
    std::fs::read_to_string(world.app.join("wzi.lock")).expect("lock")
}

#[test]
fn the_schema_plugin_writes_its_output_and_the_lock_trusts_it() {
    let world = world("schema");
    locked(&world);

    let before = wzi(&world.app, &["run"]);
    assert!(!before.status.success());
    assert!(text(&before).contains("missing-trust"), "{}", text(&before));

    let trusted = wzi(&world.app, &["audit", "--trust"]);
    assert!(trusted.status.success(), "{}", text(&trusted));
    assert_eq!(
        std::fs::read_to_string(world.app.join(OUTPUT)).expect("generated"),
        GENERATED
    );
    assert!(lock(&world).contains("[[trust]]"));
    assert_eq!(entries(&world.app.join(".wzi/cache/build")), 1);
    assert_eq!(entries(&world.app.join(".wzi/stage")), 0);

    std::fs::write(
        world.app.join("src/main.wzi"),
        "import records\n\nfn main() uses io {\n    let order = records.Order(id: 1, customer: \"ada\")\n    print(order.customer)\n}\n",
    )
    .expect("main");
    let run = wzi(&world.app, &["run"]);
    assert!(run.status.success(), "{}", text(&run));
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "ada");
    let again = wzi(&world.app, &["audit", "--trust"]);
    assert!(
        text(&again).contains("from the build cache"),
        "{}",
        text(&again)
    );
}

const ZSTD_ERRORS: &str = "pub enum ZstdError {
    DstTooSmall
    Other(Int)
}

pub fn from_code(code: Int64) -> ZstdError {
    if code == -70 { DstTooSmall } else { Other(code) }
}
";
const ZSTD_CONTRACT: &str = r#"{
  "binding": "zstd", "library": "libzstd", "imports": ["zstd_errors", "zstd_errors.ZstdError"],
  "trust": "trusted-native", "affinity": "any", "twin": "none", "error": "ZstdError",
  "functions": [
    {"signature": "decompress(dst: inout Bytes, src: read Bytes) -> Result<Int, ZstdError>",
     "symbol": "ZSTD_decompress", "returns": "size-or-error", "blocking": "bounded", "callbacks": "none", "cleanup": "none"}
  ]
}"#;

#[test]
fn the_binding_plugin_places_the_binding_a_native_contract_describes() {
    let world = world("binding");
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/v0.3/packages");
    copy(
        &examples.join("wizzy_binding"),
        &world.parent.join("wizzy_binding"),
    );
    std::fs::write(
        world.app.join("wzi.toml"),
        "[package]
name = \"inventory\"
version = \"0.3.0\"

[dependencies]
wizzy_binding = { path = \"../wizzy_binding\" }

[build.bindings]
plugin = \"wizzy_binding\"
inputs = [\"native/*.json\"]
outputs = [\"src/zstd_binding.wzi\"]
",
    )
    .expect("package file");
    std::fs::create_dir_all(world.app.join("native")).expect("native");
    std::fs::write(world.app.join("native/zstd.json"), ZSTD_CONTRACT).expect("contract");
    std::fs::write(world.app.join("src/zstd_errors.wzi"), ZSTD_ERRORS).expect("errors");
    locked(&world);

    let trusted = wzi(&world.app, &["audit", "--trust"]);
    assert!(trusted.status.success(), "{}", text(&trusted));
    let binding = std::fs::read_to_string(world.app.join("src/zstd_binding.wzi")).expect("binding");
    assert!(
        binding.contains("pub binding zstd from \"libzstd\""),
        "{binding}"
    );
    assert!(lock(&world).contains("[[trust]]"));
}

#[test]
fn a_plugin_that_oversteps_its_declaration_is_refused_and_diagnosed() {
    let write_records = "    write_records(work)
";
    for (label, imports, uses, body, code, needle) in [
        (
            "scope",
            "",
            "fs",
            format!(
                "{write_records}    match work.read_text(\"../../app/wzi.toml\") {{
        Ok(_) => Ok(())
        Err(error) => Err(\"{{error}}\")
    }}"
            ),
            "plugin-failed",
            "beneath its directory",
        ),
        (
            "stray",
            "",
            "fs",
            format!(
                "{write_records}    let _ = work.write_text(\"src/stray.wzi\", \"x\")
    Ok(())"
            ),
            "undeclared-output",
            "src/stray.wzi",
        ),
        (
            "network",
            "import std.net
",
            "fs, net.connect",
            "    let host = net.host(caps, \"127.0.0.1\").unwrap()
    let _ = net.connect(host, 9)
    Ok(())"
                .to_string(),
            "undeclared-effect",
            "net",
        ),
        (
            "clock",
            "import std.time as time
",
            "fs, time",
            "    let _ = time.now_ms()
    Ok(())"
                .to_string(),
            "undeclared-effect",
            "time",
        ),
    ] {
        let world = world(label);
        set_plugin(&world, imports, uses, &body);
        locked(&world);
        let output = wzi(&world.app, &["audit", "--trust"]);
        let shown = text(&output);
        assert!(!output.status.success(), "{label}: {shown}");
        assert!(shown.contains(code), "{label}: {shown}");
        assert!(shown.contains(needle), "{label}: {shown}");
        leaves_nothing(&world);
    }
}
