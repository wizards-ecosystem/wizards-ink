use super::*;
use std::fmt::Write as _;

fn check(host: &Host, target: Option<&str>, diagnostics: Option<&str>) {
    let levels = supported_levels();
    let mut args = vec![
        "project-check",
        "app",
        "/std",
        env!("CARGO_PKG_VERSION"),
        &levels,
    ];
    args.extend(target);
    let mut driver = frontend_driver(&args, host, b"");
    let code = run_frontend(&mut driver).code;
    if let Some(reason) = diagnostics {
        assert_eq!(code, 1);
        if reason == "unknown-module" {
            assert!(driver.stderr.is_empty(), "{}", driver.stderr);
            assert!(String::from_utf8_lossy(&driver.stdout).contains(reason));
        } else {
            assert!(driver.stdout.is_empty());
            assert!(driver.stderr.contains(reason), "{}", driver.stderr);
        }
    } else {
        assert_eq!(code, 0, "{}", driver.stderr);
        assert!(driver.stderr.is_empty(), "{}", driver.stderr);
        assert_eq!(driver.stdout, b"app: ok\n");
    }
}

fn graph(plugin_version: Option<&str>, target: Option<&str>) -> (Host, String) {
    let mut host = standard_files();
    let mut app = String::from(
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\nhelper = { version = \"1.0.0\" }\n",
    );
    if plugin_version.is_some() {
        app.push_str(
            r#"builder = { version = "2.0.0" }
[build.prepare]
plugin = "builder"
inputs = ["input.txt"]
outputs = ["output.txt"]
"#,
        );
    }
    host.files.insert("/app/wzi.toml".into(), app.into_bytes());
    host.files.insert(
        "/app/src/main.wzi".into(),
        b"import helper.tools\nfn main() { assert tools.answer() == 42 }\n".to_vec(),
    );
    let mut lock = String::from(
        "lock = \"wizzy.lock-v1\"\ntoolchain = { version = \"0.3.0\" }\nroot = { name = \"app\" }\n",
    );
    let mut cached = String::new();
    for (name, version) in [
        ("builder", "1.1.0"),
        ("builder", "2.0.0"),
        ("helper", "1.1.0"),
    ] {
        if version == "2.0.0" && plugin_version.is_none() {
            continue;
        }
        let mut manifest = format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\n");
        let mut dependencies = "[]";
        let mut facts = "[]";
        let mut file = "src/tools.wzi";
        let source = if name == "helper" {
            let targets =
                target.map_or_else(String::new, |os| format!(", targets = [\"{os}\"]"));
            writeln!(
                manifest,
                "[dependencies]\nbuilder = {{ version = \"1.0.0\"{targets} }}"
            )
            .unwrap();
            dependencies = "[\"builder@1.1.0\"]";
            if plugin_version.is_none() {
                "import builder.tools as source\npub fn answer() -> Int { source.answer() }\n"
            } else {
                "pub fn answer() -> Int { 42 }\n"
            }
        } else if plugin_version == Some(version) {
            manifest.push_str(
                "[plugin]\nentry = \"main\"\nreads = \"inputs\"\nwrites = \"outputs\"\ndeterminism = \"reproducible\"\n",
            );
            file = "src/main.wzi";
            facts = "[\"determinism:reproducible\", \"entry:main\"]";
            "pub fn marker() -> Int { 1 }\n"
        } else {
            "pub fn answer() -> Int { 42 }\n"
        };
        let files = [
            (file.to_string(), source.as_bytes().to_vec()),
            ("wzi.toml".to_string(), manifest.into_bytes()),
        ];
        let tree = wizc::package::tree_digest(&files);
        let root = format!("/app/.wzi/cache/{tree}");
        for (path, bytes) in files {
            host.files.insert(format!("{root}/{path}"), bytes);
        }
        if name == "builder" && version == "1.1.0" {
            cached = root;
        }
        write!(
            lock,
            r#"
[[package]]
name = "{name}"
version = "{version}"
source = "registry:main"
tree = "{tree}"
dependencies = {dependencies}
authority = {{ declared = [], inferred = [] }}
native = []
plugins = {facts}
"#
        )
        .unwrap();
    }
    host.files.insert("/app/wzi.lock".into(), lock.into_bytes());
    (host, cached)
}

#[test]
fn a_locked_registry_graph_uses_only_verified_cached_trees() {
    let (mut host, cached) = graph(None, None);
    check(&host, None, None);
    let mut signed = host.clone();
    signed
        .files
        .get_mut("/app/wzi.toml")
        .unwrap()
        .extend_from_slice(b"[policy]\nrequire_provenance = \"signed\"\n");
    check(&signed, None, Some("provenance-required"));
    host.files
        .insert(format!("{cached}/src/tools.wzi"), Vec::new());
    check(&host, None, Some("artifact-mismatch"));
    check(&graph(Some("2.0.0"), None).0, None, Some("missing-trust"));
    check(&graph(Some("1.1.0"), None).0, None, Some("not-a-plugin"));
}

#[test]
fn a_target_filters_root_and_transitive_edges_only_after_validation() {
    let (mut direct, cached) = graph(None, None);
    let package = direct.files.get_mut("/app/wzi.toml").unwrap();
    let source = String::from_utf8(package.clone()).unwrap().replace(
        "helper = { version = \"1.0.0\" }",
        "helper = { version = \"1.0.0\", targets = [\"linux\"] }",
    );
    *package = source.into_bytes();
    let (transitive, _) = graph(None, Some("linux"));
    for host in [&direct, &transitive] {
        check(host, Some("linux"), None);
        check(host, Some("windows"), Some("unknown-module"));
        check(host, None, Some("host target was not supplied"));
    }
    direct
        .files
        .insert(format!("{cached}/src/tools.wzi"), Vec::new());
    check(&direct, Some("windows"), Some("artifact-mismatch"));
}

#[test]
fn a_signed_lock_binds_the_publisher_to_the_exact_cached_release() {
    use ct_codecs::{Base64, Encoder};
    use ed25519_compact::{KeyPair, Seed};
    use wizexec::sha256::sha256_hex;

    fn encode(bytes: &[u8]) -> String {
        format!("ed25519:{}", Base64::encode_to_string(bytes).unwrap())
    }

    let registry = KeyPair::from_seed(Seed::new([1; 32]));
    let publisher = KeyPair::from_seed(Seed::new([2; 32]));
    let pinned = encode(&registry.pk[..]);
    let key = encode(&publisher.pk[..]);
    let mut host = standard_files();
    let app = format!(
        r#"[package]
name = "app"
version = "0.1.0"
[dependencies]
helper = {{ version = "1.0.0" }}
[registries]
main = {{ path = "registry", key = "{pinned}" }}
[policy]
require_provenance = "signed"
"#
    );
    host.files.insert("/app/wzi.toml".into(), app.into_bytes());
    host.files.insert(
        "/app/src/main.wzi".into(),
        b"import helper.tools\nfn main() { assert tools.answer() == 42 }\n".to_vec(),
    );
    let manifest = b"[package]\nname = \"helper\"\nversion = \"1.0.0\"\n";
    let source = b"pub fn answer() -> Int { 42 }\n";
    let files = [
        ("src/tools.wzi".to_string(), source.to_vec()),
        ("wzi.toml".to_string(), manifest.to_vec()),
    ];
    let tree = wizc::package::tree_digest(&files);
    for (file, bytes) in files {
        host.files
            .insert(format!("/app/.wzi/cache/{tree}/{file}"), bytes);
    }
    let digest = sha256_hex(manifest);
    let message = format!("helper\x001.0.0\0{tree}\0{digest}");
    let signature = publisher.sk.sign(message.as_bytes(), None);
    let mut probe = |registry: &str, author: &str, proof: &[u8], reason| {
        let signature = encode(proof);
        let lock = format!(
            r#"lock = "wizzy.lock-v1"
toolchain = {{ version = "0.3.0" }}
root = {{ name = "app" }}
[[package]]
name = "helper"
version = "1.0.0"
source = "registry:main"
tree = "{tree}"
dependencies = []
authority = {{ declared = [], inferred = [] }}
native = []
plugins = []
provenance = {{ registry = "{registry}", publisher = "{author}", signature = "{signature}" }}
"#
        );
        host.files.insert("/app/wzi.lock".into(), lock.into_bytes());
        check(&host, None, reason);
    };
    probe(&pinned, &key, &signature[..], None);
    probe(&key, &key, &signature[..], Some("lockfile-stale"));
    let invalid = Some("signature-invalid");
    let wrong = publisher.sk.sign(b"another release", None);
    probe(&pinned, &key, &wrong[..], invalid);
    let mut identity = [0; 32];
    identity[0] = 1;
    probe(&pinned, &encode(&identity), &signature[..], invalid);
    let mut noncanonical = signature[..].to_vec();
    noncanonical[32..].fill(255);
    probe(&pinned, &key, &noncanonical, invalid);
}

#[test]
fn a_tool_free_build_step_is_loaded_only_while_its_trust_holds() {
    use std::fs;
    use wizc::package::{Project, load_graph, trust, update};
    use wizexec::sha256::sha256_hex;

    const INPUT: &str = "native/input.txt";
    const OUTPUT: &str = "native/fixture.so";
    const PAYLOAD: &[u8] = b"fixture library bytes\n";
    const APP: &str = r#"
[package]
name = "app"
version = "0.1.0"

[dependencies]
builder = { path = "../builder" }

[build.prepare]
plugin = "builder"
inputs = ["native/*.txt", "native/input.txt"]
outputs = ["native/fixture.so"]
libraries = { fixture = "native/fixture.so" }
"#;
    const PLUGIN: &str = r#"
[package]
name = "builder"
version = "0.1.0"

[plugin]
entry = "main"
reads = "inputs"
writes = "outputs"
tools = []
native_compiler = true
determinism = "reproducible"
"#;
    const BUILDER: &str = r#"
import std.fs

pub fn main(caps: Caps) -> Result<(), fs.Error> uses fs {
    let root = try fs.read_write(caps, ".")
    let input = try root.read_bytes("native/input.txt")
    root.write_bytes("native/fixture.so", input)
}
"#;

    let root = std::env::temp_dir().join(format!("wizzy-build-trust-{}", std::process::id()));
    fs::create_dir(&root).expect("a fresh build trust fixture");
    let app = root.join("app");
    for (name, contents) in [
        ("app/wzi.toml", APP.as_bytes()),
        ("app/src/main.wzi", b"fn main() {}\n"),
        ("app/native/input.txt", PAYLOAD),
        ("builder/wzi.toml", PLUGIN.as_bytes()),
        ("builder/src/main.wzi", BUILDER.as_bytes()),
    ] {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    let request = CompilerRequest::new(CompilerProfile::default());
    update(&request, &app, true, &[]).expect("stage 0 locks the build dependency");
    trust(&request, &app).expect("stage 0 runs and trusts the tool-free plugin");
    let output = fs::read(app.join(OUTPUT)).unwrap();
    assert_eq!(output, PAYLOAD);
    let lock = fs::read_to_string(app.join("wzi.lock")).unwrap();
    assert!(lock.contains("[[library]]"));

    let mut host = standard_files();
    for name in [
        "app/wzi.toml",
        "app/wzi.lock",
        "app/src/main.wzi",
        "app/native/input.txt",
        "app/native/fixture.so",
        "builder/wzi.toml",
        "builder/src/main.wzi",
    ] {
        host.files
            .insert(format!("/{name}"), fs::read(root.join(name)).unwrap());
    }
    check(&host, None, None);

    let library_pin = format!("sha256 = \"{}\"", sha256_hex(&output));
    let bad_digest = "0".repeat(64);
    let changed_library = lock.replace(&library_pin, &format!("sha256 = \"{bad_digest}\""));
    assert_ne!(changed_library, lock);
    let retired = lock.replace("step = \"prepare\"", "step = \"retired\"");
    let project = Project::ambient(&app).unwrap();
    for (name, changed, code) in [
        (INPUT, b"changed input\n".to_vec(), "missing-trust"),
        (OUTPUT, b"changed output\n".to_vec(), "missing-trust"),
        ("wzi.lock", changed_library.into_bytes(), "missing-trust"),
        ("wzi.lock", retired.into_bytes(), "lockfile-stale"),
    ] {
        let path = app.join(name);
        let saved = fs::read(&path).unwrap();
        fs::write(&path, &changed).unwrap();
        let request = CompilerRequest::new(CompilerProfile::default());
        let seed = load_graph(&request, &project).expect_err("the seed refuses altered trust");
        assert_eq!(seed.code(), code, "{seed}");
        fs::write(path, saved).unwrap();

        let mut changed_host = host.clone();
        changed_host.files.insert(format!("/app/{name}"), changed);
        check(&changed_host, None, Some(&seed.to_string()));
    }
    drop(project);
    fs::remove_dir_all(root).unwrap();
}
