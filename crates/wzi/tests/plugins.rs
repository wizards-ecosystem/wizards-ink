//! Build plugins, driven the way a person drives them: a step in the consumer, a plugin package, `wzi audit --trust`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use wizc::compiler_control::{CompilerProfile, CompilerRequest};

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

fn set_plugin(world: &World, body: &str) {
    let main = format!(
        "import std.fs\n\nfn write_records(work: fs.Dir) uses fs.write {{\n    let _ = work.write_text(\"{OUTPUT}\", \"generated\\n\")\n}}\n\npub fn main(caps: Caps) -> Result<(), String> uses fs {{\n    let work = fs.read_write(caps, \".\").unwrap()\n{body}\n}}\n"
    );
    std::fs::write(world.parent.join("wizzy_schema/src/main.wzi"), main).expect("plugin");
}

fn entries(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, Iterator::count)
}

fn lock(world: &World) -> String {
    std::fs::read_to_string(world.app.join("wzi.lock")).expect("lock")
}

fn leaves_nothing(world: &World) {
    assert_eq!(entries(&world.app.join(".wzi/cache/build")), 0);
    assert_eq!(entries(&world.app.join(".wzi/stage")), 0);
    assert!(!world.app.join(OUTPUT).exists());
    assert!(!lock(world).contains("[[trust]]"), "{}", lock(world));
}

fn refused(world: &World, code: &str) -> String {
    locked(world);
    let output = wzi(&world.app, &["audit", "--trust"]);
    let shown = text(&output);
    assert!(!output.status.success(), "{shown}");
    assert!(shown.contains(code), "{shown}");
    leaves_nothing(world);
    shown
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

#[test]
fn a_changed_input_or_output_needs_the_trust_again_and_keys_a_new_cache_entry() {
    let world = world("changed");
    locked(&world);
    assert!(wzi(&world.app, &["audit", "--trust"]).status.success());

    std::fs::write(world.app.join("schema/orders.json"), LINES).expect("edit");
    let edited = wzi(&world.app, &["run"]);
    assert!(text(&edited).contains("missing-trust"), "{}", text(&edited));
    assert!(wzi(&world.app, &["audit", "--trust"]).status.success());
    assert_eq!(entries(&world.app.join(".wzi/cache/build")), 2);

    std::fs::write(world.app.join(OUTPUT), "pub struct Forged {}\n").expect("forge");
    let forged = wzi(&world.app, &["run"]);
    assert!(text(&forged).contains("missing-trust"), "{}", text(&forged));
}

#[test]
fn an_undeclared_output_discards_the_stage() {
    let world = world("undeclared");
    set_plugin(
        &world,
        "    write_records(work)\n    let _ = work.write_text(\"src/stray.wzi\", \"x\")\n    Ok(())",
    );
    let shown = refused(&world, "undeclared-output");
    assert!(shown.contains("src/stray.wzi"), "{shown}");
}

#[test]
fn a_failing_panicking_or_runaway_plugin_leaves_no_cache_entry() {
    for (label, body, expected) in [
        (
            "fails",
            "    write_records(work)\n    Err(\"boom\")",
            "boom",
        ),
        (
            "panics",
            "    write_records(work)\n    panic(\"stopped\")",
            "stopped",
        ),
        (
            "runs-away",
            "    write_records(work)\n    let _ = deeper(0)\n    Ok(())",
            "resource limit",
        ),
    ] {
        let world = world(label);
        set_plugin(&world, body);
        let mut main = std::fs::read_to_string(world.parent.join("wizzy_schema/src/main.wzi"))
            .expect("plugin");
        main.push_str("\nfn deeper(depth: Int) -> Int {\n    deeper(depth + 1) + 1\n}\n");
        std::fs::write(world.parent.join("wizzy_schema/src/main.wzi"), main).expect("plugin");
        let shown = refused(&world, "plugin-failed");
        assert!(shown.contains(expected), "{label}: {shown}");
    }
}

#[test]
fn a_cancelled_request_discards_the_stage() {
    let world = world("cancelled");
    set_plugin(
        &world,
        "    write_records(work)\n    var count = 0\n    while count < 3000000 {\n        count += 1\n    }\n    Ok(())",
    );
    locked(&world);
    let request = CompilerRequest::new(CompilerProfile::default());
    let handle = request.cancel_handle();
    let stages = world.app.join(".wzi/stage");
    let watcher = std::thread::spawn(move || {
        let give_up = std::time::Instant::now() + std::time::Duration::from_mins(1);
        while entries(&stages) == 0 && std::time::Instant::now() < give_up {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        handle.cancel();
    });
    let error = wizc::package::trust(&request, &world.app).expect_err("cancelled mid-run");
    watcher.join().expect("watcher");
    assert_eq!(error.code(), "compiler-cancelled");
    leaves_nothing(&world);
}

#[test]
fn a_plugin_that_exercises_more_than_it_declares_is_refused_at_launch() {
    let world = world("effects");
    set_plugin(&world, "    print(\"hello\")\n    Ok(())");
    let mut main = std::fs::read_to_string(world.parent.join("wizzy_schema/src/main.wzi"))
        .expect("plugin")
        .replace("uses fs {", "uses fs, io {");
    main.push('\n');
    std::fs::write(world.parent.join("wizzy_schema/src/main.wzi"), main).expect("plugin");
    let shown = refused(&world, "undeclared-effect");
    assert!(shown.contains("io"), "{shown}");
    assert!(shown.contains("path scope"), "{shown}");
}

#[test]
fn a_plugin_cannot_read_beyond_its_inputs_and_staging_directory() {
    let world = world("scope");
    set_plugin(
        &world,
        "    write_records(work)\n    match work.read_text(\"../../app/wzi.toml\") {\n        Ok(_) => Ok(())\n        Err(error) => Err(\"{error}\")\n    }",
    );
    let shown = refused(&world, "plugin-failed");
    assert!(shown.contains("beneath its directory"), "{shown}");
}

#[test]
fn a_declared_tool_that_is_not_installed_stops_the_step() {
    let world = world("tool");
    let plugin = world.parent.join("wizzy_schema/wzi.toml");
    let declared = std::fs::read_to_string(&plugin)
        .expect("plugin file")
        .replace("tools = []", "tools = [\"wizzy-no-such-tool\"]");
    std::fs::write(plugin, declared).expect("plugin file");
    refused(&world, "tool-not-found");
}

#[test]
fn the_declaration_is_closed_and_a_plugin_runs_only_for_a_step() {
    let world = world("closed");
    for (file, code) in [
        (
            app_file("\n[scripts]\nbuild = \"make\"\n"),
            "unknown-package-field",
        ),
        (
            app_file(
                "\n[build.again]\nplugin = \"missing\"\ninputs = [\"a\"]\noutputs = [\"b\"]\n",
            ),
            "invalid-package-field",
        ),
        (
            app_file(
                "\n[build.twice]\nplugin = \"wizzy_schema\"\ninputs = [\"schema/*.json\"]\noutputs = [\"src/records.wzi\"]\n",
            ),
            "duplicate-output",
        ),
        (
            app_file(
                "\n[build.wide]\nplugin = \"wizzy_schema\"\ninputs = [\"../secrets/*\"]\noutputs = [\"out.txt\"]\n",
            ),
            "invalid-package-field",
        ),
    ] {
        std::fs::write(world.app.join("wzi.toml"), file).expect("package file");
        let output = wzi(&world.app, &["update"]);
        assert!(!output.status.success(), "{code}");
        assert!(text(&output).contains(code), "{code}: {}", text(&output));
    }

    std::fs::write(world.app.join("wzi.toml"), app_file("")).expect("package file");
    let plugin = world.parent.join("wizzy_schema/wzi.toml");
    let declared = std::fs::read_to_string(&plugin).expect("plugin file");
    std::fs::write(
        &plugin,
        format!("{declared}\n[build.inner]\nplugin = \"x\"\ninputs = [\"a\"]\noutputs = [\"b\"]\n"),
    )
    .expect("plugin file");
    let output = wzi(&world.app, &["update"]);
    assert!(
        text(&output).contains("root-only-table"),
        "{}",
        text(&output)
    );

    std::fs::write(&plugin, declared).expect("plugin file");
    std::fs::write(
        world.app.join("wzi.toml"),
        "[package]\nname = \"inventory\"\nversion = \"0.3.0\"\n\n[dependencies]\nwizzy_schema = { path = \"../wizzy_schema\" }\n",
    )
    .expect("package file");
    let output = wzi(&world.app, &["update"]);
    assert!(
        text(&output).contains("unnamed-plugin"),
        "{}",
        text(&output)
    );
}
