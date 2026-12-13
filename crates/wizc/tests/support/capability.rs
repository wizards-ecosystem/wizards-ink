//! Launch grants over generated programs that exercise the scoped host operations, run under simulation.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::net::IpAddr;
use std::panic::catch_unwind;

use wizc::project::{self, ModuleData};
use wizc::vm;
use wizc::vm::fault_matrix::SimulationWorld;
use wizexec::authority::record::LaunchRecord;
use wizexec::authority::{Allowance, Launch, within};
use wizexec::execution::ExecutionProfile;
use wizir::code::Program;
use wizir::reach::{Entry, reach};

use super::generated::{Choices, Rng, SEEDS, per_seed};
use super::shrink;

const SAMPLE_CASES: usize = 3;

/// Every file holds its own path, so a read shows where it landed whatever spelling reached it.
const WORLD: &str = r#"{
    "directories": ["/w", "/w/in", "/w/in/sub", "/w/out", "/w/IN"],
    "files": {"/w/in/a": "/w/in/a", "/w/in/sub/b": "/w/in/sub/b", "/w/out/s": "/w/out/s",
              "/w/secret": "/w/secret", "/w/IN/a": "/w/IN/a"},
    "links": {"/w/in/up": "../out", "/w/in/abs": "/w/out", "/w/in/loop": "sub", "/w/in/sub/back": "../a"},
    "roots": ["/"],
    "env": {"A": "value-A", "B": "value-B", "C": "value-C", "a": "value-a"},
    "processes": [{"exe": "/bin/echo"}, {"exe": "./emit"}, {"exe": "echo"}],
    "network": {
        "names": [{"name": "example.com", "answers": [["93.184.216.34"]]},
                  {"name": "example.org", "answers": [["93.184.216.35"]]},
                  {"name": "sub.example.com", "answers": [["93.184.216.36"]]}],
        "servers": [
            {"address": "93.184.216.34", "port": 80}, {"address": "93.184.216.34", "port": 443},
            {"address": "93.184.216.34", "port": 8080}, {"address": "93.184.216.35", "port": 80},
            {"address": "93.184.216.35", "port": 443}, {"address": "93.184.216.36", "port": 443},
            {"address": "10.0.0.5", "port": 80}, {"address": "10.0.0.5", "port": 443},
            {"address": "::1", "port": 8080}, {"address": "::1", "port": 80},
            {"address": "127.0.0.1", "port": 8080}
        ]
    }
}"#;

/// Directory grants as written and the directory each names once its links are followed.
const DIRECTORY_GRANTS: &[(&str, &str)] = &[
    ("/w/in", "/w/in"),
    ("/w/in/", "/w/in"),
    ("/w//in", "/w/in"),
    ("/w/./in", "/w/in"),
    ("/w/out/../in", "/w/in"),
    ("/w/in/sub", "/w/in/sub"),
    ("/w/out", "/w/out"),
    ("/w/IN", "/w/IN"),
    ("/w/in/up", "/w/out"),
];

const DIRECTORIES: &[&str] = &[
    "/w/in",
    "/w/in/",
    "/w//in",
    "/w/./in",
    "/w/in/.",
    "/w/out/../in",
    "/w/in/sub/..",
    "/w/IN",
    "/w/in.",
    "/w/in/sub",
    "/w",
    "/",
    "/w/out",
    "w/in",
    "/w/in/up",
    "/w/in/abs",
    "/w/in/loop",
    "/w/in/../out",
    "/w/in/sub/../../out",
    "//w/in",
    "/W/in",
    "/w/in/sub/back",
];

const FILES: &[&str] = &[
    "a",
    "sub/b",
    "./a",
    "sub//b",
    "sub/../a",
    "../out/s",
    "up/s",
    "abs/s",
    "loop/b",
    "sub/back",
    "/w/out/s",
    "../secret",
    "s",
    "A",
    "a.",
    "../in/a",
    "b",
    "..",
    ".",
];

/// The files a plain read beneath each directory finds.
fn inside(directory: &str) -> &'static [&'static str] {
    match directory {
        "/w/in" => &["a", "sub/b"],
        "/w/in/sub" => &["b"],
        "/w/out" => &["s"],
        "/w/IN" => &["a"],
        _ => &[],
    }
}

const VARIABLES: &[&str] = &["A", "B", "C", "a", "D", "A,B"];
const VARIABLE_GRANTS: &[&str] = &["A", "A,B", "B,C", "a", "C"];

const EXECUTABLES: &[&str] = &[
    "/bin/echo",
    "/bin//echo",
    "/bin/./echo",
    "/BIN/echo",
    "echo",
    "/bin/echo/.",
    "./emit",
    "emit",
    "/bin/../bin/echo",
];
const EXECUTABLE_GRANTS: &[&str] = &["/bin/echo", "./emit", "/bin//echo", "echo"];

const HOSTS: &[&str] = &[
    "example.com",
    "EXAMPLE.com",
    "example.com.",
    "example.org",
    "sub.example.com",
    "10.0.0.5",
    "010.0.0.5",
    "::1",
    "[::1]",
    "0:0::1",
    "127.0.0.1",
    "::ffff:10.0.0.5",
    "93.184.216.34",
];
const PORTS: &[u16] = &[80, 443, 8080];
const HOST_GRANTS: &[&str] = &[
    "example.com",
    "Example.COM",
    "example.com:443",
    "10.0.0.5",
    "10.0.0.5:80",
    "[::1]:8080",
    "[0:0:0:0:0:0:0:1]",
    "::1",
    "example.com.",
    "example.org:80",
];

#[derive(Clone, Copy, Debug)]
enum Op {
    Read {
        directory: &'static str,
        file: &'static str,
    },
    Variable(&'static str),
    Spawn(&'static str),
    Connect {
        host: &'static str,
        port: u16,
    },
}

impl Op {
    fn effect(self) -> &'static str {
        match self {
            Self::Read { .. } => "fs.read",
            Self::Variable(_) => "env",
            Self::Spawn(_) => "process",
            Self::Connect { .. } => "net.connect",
        }
    }

    /// Whether `line` is this operation kept from what it asked for: a denial, or a variable the scope hides.
    fn refused(self, line: &str) -> bool {
        line.contains("denied") || (matches!(self, Self::Variable(_)) && line == "none")
    }

    fn generate(rng: &mut impl Choices) -> Self {
        match rng.below(4) {
            0 if rng.below(3) == 0 => {
                let (directory, named) = DIRECTORY_GRANTS[rng.below(DIRECTORY_GRANTS.len())];
                let files = inside(named);
                Self::Read {
                    directory,
                    file: files[rng.below(files.len())],
                }
            }
            0 => Self::Read {
                directory: DIRECTORIES[rng.below(DIRECTORIES.len())],
                file: FILES[rng.below(FILES.len())],
            },
            1 => Self::Variable(VARIABLES[rng.below(VARIABLES.len())]),
            2 => Self::Spawn(EXECUTABLES[rng.below(EXECUTABLES.len())]),
            _ => Self::Connect {
                host: HOSTS[rng.below(HOSTS.len())],
                port: PORTS[rng.below(PORTS.len())],
            },
        }
    }

    fn statement(self) -> String {
        match self {
            Self::Read { directory, file } => format!(
                "    match fs.read_only(caps, \"{directory}\") {{\n        Ok(dir) => print(said(dir.read_text(\"{file}\")))\n        Err(fs.Error.Denied(_)) => print(\"open denied\")\n        Err(_) => print(\"open failed\")\n    }}\n"
            ),
            Self::Variable(name) => {
                format!("    print(found(env.get(env.vars(caps), \"{name}\")))\n")
            }
            Self::Spawn(exe) => format!(
                "    match process.spawn(process.runner(caps), command(\"{exe}\")) {{\n        Ok(child) => {{\n            let _ = process.wait(child)\n            print(\"spawned\")\n        }}\n        Err(process.Error.Denied(_)) => print(\"denied\")\n        Err(_) => print(\"failed\")\n    }}\n"
            ),
            Self::Connect { host, port } => format!(
                "    match net.host(caps, \"{host}\") {{\n        Ok(host) => {{\n            match net.connect(host, {port}) {{\n                Ok(socket) => {{\n                    close(socket)\n                    print(\"connected\")\n                }}\n                Err(net.Error.Denied(_)) => print(\"connect denied\")\n                Err(_) => print(\"connect failed\")\n            }}\n        }}\n        Err(net.Error.Denied(_)) => print(\"host denied\")\n        Err(_) => print(\"host failed\")\n    }}\n"
            ),
        }
    }
}

const SAID: &str = "fn said(found: Result<String, fs.Error>) -> String {\n    match found {\n        Ok(text) => \"read {text}\"\n        Err(fs.Error.Denied(_)) => \"read denied\"\n        Err(_) => \"read failed\"\n    }\n}\n";
const FOUND: &str = "fn found(value: String?) -> String {\n    value ?? \"none\"\n}\n";
const COMMAND: &str = "fn command(exe: String) -> process.Command {\n    process.Command(\n        exe: exe,\n        argv: [exe],\n        cwd: \".\",\n        env: [],\n        stdin: process.Stdio.Null,\n        stdout: process.Stdio.Null,\n        stderr: process.Stdio.Null,\n    )\n}\n";

/// The effects a program of `ops` reaches, as the generator knows them.
fn required(ops: &[Op]) -> BTreeSet<&'static str> {
    std::iter::once("io")
        .chain(ops.iter().map(|op| op.effect()))
        .collect()
}

fn source(ops: &[Op]) -> String {
    let effects = required(ops);
    let mut imports = String::new();
    let mut helpers = String::new();
    for (effect, module, helper) in [
        ("fs.read", "fs", SAID),
        ("env", "env", FOUND),
        ("process", "process", COMMAND),
        ("net.connect", "net", ""),
    ] {
        if effects.contains(effect) {
            let _ = writeln!(imports, "import std.{module}");
            helpers.push('\n');
            helpers.push_str(helper);
        }
    }
    let uses: Vec<&str> = effects.iter().copied().collect();
    let mut text = format!(
        "{imports}{helpers}\nfn main(caps: Caps) uses {} {{\n",
        uses.join(", ")
    );
    for op in ops {
        text.push_str(&op.statement());
    }
    text.push_str("}\n");
    text
}

/// One `--allow` flag: an effect, whole or scoped to one target.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Grant {
    effect: &'static str,
    target: Option<&'static str>,
}

impl Grant {
    fn flag(&self) -> String {
        match self.target {
            Some(target) => format!("{}:{target}", self.effect),
            None => self.effect.to_string(),
        }
    }
}

fn flags(grants: &[Grant]) -> Vec<String> {
    grants.iter().map(Grant::flag).collect()
}

/// The grants a user might give a program reaching `effects`: each whole, through its namespace, scoped to one or
/// two targets, or now and then left out.
fn generate_grants(rng: &mut impl Choices, effects: &BTreeSet<&'static str>) -> Vec<Grant> {
    let mut grants = Vec::new();
    for &effect in effects {
        let (namespace, targets): (&'static str, &[&'static str]) = match effect {
            "fs.read" => ("fs", &[]),
            "env" => ("env", VARIABLE_GRANTS),
            "process" => ("process", EXECUTABLE_GRANTS),
            "net.connect" => ("net", HOST_GRANTS),
            _ => (effect, &[]),
        };
        let directories: Vec<&'static str> = DIRECTORY_GRANTS.iter().map(|(at, _)| *at).collect();
        let targets = if effect == "fs.read" {
            &directories[..]
        } else {
            targets
        };
        match rng.below(8) {
            _ if targets.is_empty() => grants.push(Grant {
                effect,
                target: None,
            }),
            0 => {}
            1 => grants.push(Grant {
                effect: namespace,
                target: None,
            }),
            2 => grants.push(Grant {
                effect,
                target: None,
            }),
            _ => {
                for _ in 0..=rng.below(2) {
                    grants.push(Grant {
                        effect: if rng.below(4) == 0 { namespace } else { effect },
                        target: Some(targets[rng.below(targets.len())]),
                    });
                }
            }
        }
    }
    grants
}

/// One grant more than `grants`: whole or scoped, for an effect the program may or may not reach.
fn wider(rng: &mut impl Choices, grants: &[Grant]) -> Vec<Grant> {
    let every: BTreeSet<&'static str> = ["io", "fs.read", "env", "process", "net.connect", "time"]
        .into_iter()
        .collect();
    let mut wider = grants.to_vec();
    let more = generate_grants(rng, &every);
    if !more.is_empty() {
        wider.push(more[rng.below(more.len())].clone());
    }
    wider
}

struct Compiled {
    modules: Vec<ModuleData>,
    checked: wizc::check::Checked,
    program: Program,
}

fn compile(source: &str) -> Result<Compiled, String> {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string())
            .map_err(|e| e.to_string())?,
    ])
    .map_err(|error| error.to_string())?;
    let checked = project::check_modules(&modules, 0).map_err(|error| error.to_string())?;
    let errors: Vec<String> = modules
        .iter()
        .flat_map(|module| module.syntax_diagnostics())
        .chain(
            checked
                .module_tables()
                .iter()
                .flat_map(|tables| tables.diagnostics.iter().cloned()),
        )
        .filter(|diagnostic| diagnostic.severity == wizc::diagnostics::Severity::Error)
        .map(|diagnostic| format!("{}: {}", diagnostic.code, diagnostic.message))
        .collect();
    if !errors.is_empty() {
        return Err(format!("does not check: {errors:?}"));
    }
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let program = vm::compile(&checked, &units).map_err(|error| error.to_string())?;
    Ok(Compiled {
        modules,
        checked,
        program,
    })
}

/// The exit code, the failure and one line per operation of a run under `launch` in the simulated world.
fn run(compiled: &Compiled, launch: &Launch) -> (u8, String, Vec<String>) {
    let world = SimulationWorld::from_json(WORLD).expect("the simulated world");
    let mut driver = world.driver(wizc::interp::eval::TEST_SEED, ExecutionProfile::default());
    let units: Vec<_> = compiled.modules.iter().map(ModuleData::unit).collect();
    let result = vm::run_main_with_driver(&compiled.checked, &units, launch, &mut driver);
    (
        result.code,
        result.failure.unwrap_or_default(),
        driver.stdout_text().lines().map(str::to_string).collect(),
    )
}

fn derive(compiled: &Compiled, flags: &[String]) -> Result<Launch, String> {
    let allowance = Allowance::parse(flags, true).map_err(|error| error.to_string())?;
    Launch::derive(&compiled.program, &allowance)
        .map_err(|refusal| format!("{:?}", refusal.withheld))
}

/// What `grants` give `effect`: everything, or only the targets its scoped grants name.
fn scope_of(grants: &[Grant], effect: &str) -> Option<Vec<&'static str>> {
    if grants
        .iter()
        .any(|grant| grant.target.is_none() && within(effect, grant.effect))
    {
        return None;
    }
    Some(
        grants
            .iter()
            .filter(|grant| within(effect, grant.effect))
            .filter_map(|grant| grant.target)
            .collect(),
    )
}

/// A host grant's host and port as the flag reads.
fn endpoint(target: &str) -> (&str, Option<u16>) {
    if let Some(rest) = target.strip_prefix('[') {
        let (host, port) = rest.split_once(']').unwrap_or((rest, ""));
        return (
            host,
            port.strip_prefix(':').and_then(|port| port.parse().ok()),
        );
    }
    if target.parse::<IpAddr>().is_ok() {
        return (target, None);
    }
    match target.split_once(':') {
        Some((host, port)) => (host, port.parse().ok()),
        None => (target, None),
    }
}

fn same_host(left: &str, right: &str) -> bool {
    let bare = |host: &str| -> String {
        host.trim_start_matches('[')
            .trim_end_matches(']')
            .to_string()
    };
    match (bare(left).parse::<IpAddr>(), bare(right).parse::<IpAddr>()) {
        (Ok(left), Ok(right)) => left == right,
        (Err(_), Err(_)) => left.eq_ignore_ascii_case(right),
        _ => false,
    }
}

/// Where an operation's answer shows it left what `grants` scope it to, or a plain operation inside the scope
/// that was denied.
fn out_of_scope(op: Op, line: &str, grants: &[Grant]) -> Option<String> {
    let scope = scope_of(grants, op.effect());
    let outside = |why: &str| {
        Some(format!(
            "{op:?} answered `{line}` under {:?}: {why}",
            flags(grants)
        ))
    };
    match op {
        Op::Read { directory, file } => {
            let scope = scope?;
            let landed = line.strip_prefix("read /");
            if let Some(landed) = landed {
                let landed = format!("/{landed}");
                let named: Vec<&str> = DIRECTORY_GRANTS
                    .iter()
                    .filter(|(written, _)| scope.contains(written))
                    .map(|(_, named)| *named)
                    .collect();
                if !named
                    .iter()
                    .any(|named| landed.starts_with(&format!("{named}/")))
                {
                    return outside("it read a file outside every granted directory");
                }
            }
            let plain = DIRECTORY_GRANTS
                .iter()
                .find(|(written, named)| *written == directory && inside(named).contains(&file));
            if let Some((_, named)) = plain
                && scope.contains(&directory)
                && line != format!("read {named}/{file}")
            {
                return outside("a plain read inside a granted directory did not read it");
            }
            None
        }
        Op::Variable(name) => {
            let scope = scope?;
            let granted = scope
                .iter()
                .any(|names| names.split(',').any(|held| held == name));
            match (granted, line) {
                (false, "none") => None,
                (false, _) => outside("it read a variable no grant names"),
                (true, "none") if name != "D" => outside("a granted variable was not seen"),
                _ => None,
            }
        }
        Op::Spawn(exe) => {
            let scope = scope?;
            match (scope.contains(&exe), line) {
                (false, "denied") | (true, "spawned" | "failed") => None,
                (false, _) => outside("it started an executable no grant names"),
                (true, _) => outside("a granted executable was denied"),
            }
        }
        Op::Connect { host, port } => {
            let scope = scope?;
            let admits = |port: Option<u16>| {
                scope.iter().any(|target| {
                    let (granted, only) = endpoint(target);
                    same_host(granted, host) && (only.is_none() || port.is_none() || only == port)
                })
            };
            let allowed = admits(Some(port));
            match line {
                "host denied" if admits(None) => outside("a granted host was denied"),
                "connect denied" if allowed => outside("a granted host and port was denied"),
                "connected" | "connect failed" if !allowed => {
                    outside("it reached a host or port no grant names")
                }
                "connect denied" | "connected" | "connect failed" if !admits(None) => {
                    outside("it narrowed to a host no grant names")
                }
                _ => None,
            }
        }
    }
}

/// The grants a launch's root holds, written back as the flags that grant it.
fn printed(launch: &Launch) -> Vec<String> {
    let root = launch.root();
    root.effects()
        .iter()
        .flat_map(|effect| {
            let bounds: Vec<String> = root
                .bounds()
                .iter()
                .filter(|bound| &bound.effect == effect)
                .map(|bound| format!("{effect}:{}", bound.target))
                .collect();
            if bounds.is_empty() {
                vec![effect.clone()]
            } else {
                bounds
            }
        })
        .collect()
}

const NOISE: &[char] = &[
    ':', '.', ',', '[', ']', '/', ' ', '\0', 'A', '9', '-', '_', '*', '@', '\\', 'é', '\n',
];

/// `flag` with one character inserted, removed or replaced.
fn mutated(rng: &mut impl Choices, flag: &str) -> String {
    let mut chars: Vec<char> = flag.chars().collect();
    let at = rng.below(chars.len() + 1);
    let noise = NOISE[rng.below(NOISE.len())];
    match rng.below(3) {
        0 => chars.insert(at, noise),
        1 if at < chars.len() => {
            chars.remove(at);
        }
        _ if at < chars.len() => chars[at] = noise,
        _ => chars.push(noise),
    }
    chars.into_iter().collect()
}

/// Whether an accepted flag grants exactly what it reads: no effect outside the one it names, and with a target,
/// a bound on every effect it covers whose target is the text after its first `:`.
fn reads_as_written(compiled: &Compiled, flag: &str) -> Result<(), String> {
    let parsed = catch_unwind(|| Allowance::parse(&[flag.to_string()], true))
        .map_err(|_| format!("parsing `--allow {flag:?}` panicked"))?;
    let Ok(allowance) = parsed else {
        return Ok(());
    };
    let (effect, target) = match flag.split_once(':') {
        Some((effect, target)) => (effect, Some(target)),
        None => (flag, None),
    };
    if effect == "native" {
        return Ok(());
    }
    for standard in wizir::language::effects() {
        if allowance.permits(standard.path) && !within(standard.path, effect) {
            return Err(format!(
                "`--allow {flag:?}` permits `{}`, which it does not name",
                standard.path
            ));
        }
    }
    let reached = reach(&compiled.program, Entry::Main);
    let mut flags = vec![flag.to_string()];
    flags.extend(
        reached
            .effects
            .iter()
            .filter(|reached| !within(reached, effect))
            .map(|reached| (*reached).to_string()),
    );
    let allowance = Allowance::parse(&flags, true).map_err(|error| error.to_string())?;
    let Ok(launch) = Launch::derive(&compiled.program, &allowance) else {
        return Ok(());
    };
    let root = launch.root();
    for granted in root
        .effects()
        .iter()
        .filter(|granted| within(granted, effect))
    {
        let bounds: Vec<&str> = root
            .bounds()
            .iter()
            .filter(|bound| &bound.effect == granted)
            .map(|bound| bound.target.as_str())
            .collect();
        let expected: Vec<&str> = target.into_iter().collect();
        if bounds != expected {
            return Err(format!(
                "`--allow {flag:?}` bounds `{granted}` to {bounds:?}, not {expected:?}"
            ));
        }
    }
    Ok(())
}

/// The first property `ops` under `grants` breaks: the launch derived from the code admits exactly what the
/// grants cover, prints back as flags that derive it again and survives its record; a run under exactly the
/// derived requirement does what the unrestricted run does, and without any one required grant it never starts;
/// widening the grants keeps every answer that was not a denial; every answer stays inside its scope; and no
/// flag one character away from a generated one panics the parser or grants more than it reads.
fn violation(ops: &[Op], grants: &[Grant], seed: u64) -> Option<String> {
    let compiled = match compile(&source(ops)) {
        Ok(compiled) => compiled,
        Err(why) => return Some(format!("the generated program {why}")),
    };
    let wanted = required(ops);
    let reached: BTreeSet<&str> = reach(&compiled.program, Entry::Main).effects;
    if reached != wanted {
        return Some(format!(
            "the program reaches {reached:?}, not the {wanted:?} its operations use"
        ));
    }
    let whole: Vec<Grant> = wanted
        .iter()
        .map(|&effect| Grant {
            effect,
            target: None,
        })
        .collect();
    let open = run(&compiled, &Launch::unflagged_for(&compiled.program));
    match derive(&compiled, &flags(&whole)) {
        Ok(launch) if run(&compiled, &launch) == open => {}
        Ok(launch) => {
            return Some(format!(
                "under exactly its requirement it ran {:?}, unrestricted {open:?}",
                run(&compiled, &launch)
            ));
        }
        Err(why) => return Some(format!("its exact requirement was refused: {why}")),
    }
    for (at, left_out) in whole.iter().enumerate() {
        let mut fewer = whole.clone();
        fewer.remove(at);
        if derive(&compiled, &flags(&fewer)).is_ok() {
            return Some(format!(
                "a launch without `{}` was admitted",
                left_out.effect
            ));
        }
    }
    let covered = wanted
        .iter()
        .all(|effect| grants.iter().any(|grant| within(effect, grant.effect)));
    let launch = match derive(&compiled, &flags(grants)) {
        Ok(launch) if covered => launch,
        Ok(_) => {
            return Some(format!(
                "{:?} was admitted without a required grant",
                flags(grants)
            ));
        }
        Err(_) if !covered => return None,
        Err(why) => return Some(format!("{:?} was refused: {why}", flags(grants))),
    };
    for effect in &wanted {
        let mut expected: Vec<&str> = scope_of(grants, effect).unwrap_or_default();
        expected.sort_unstable();
        expected.dedup();
        let mut bounds: Vec<&str> = launch
            .root()
            .bounds()
            .iter()
            .filter(|bound| bound.effect == *effect)
            .map(|bound| bound.target.as_str())
            .collect();
        bounds.sort_unstable();
        if bounds != expected {
            return Some(format!(
                "{:?} bounds `{effect}` to {bounds:?}, not {expected:?}",
                flags(grants)
            ));
        }
    }
    match derive(&compiled, &printed(&launch)) {
        Ok(again) if again.root() == launch.root() => {}
        again => {
            return Some(format!(
                "{:?} printed as {:?} derives {again:?}",
                flags(grants),
                printed(&launch)
            ));
        }
    }
    let record = LaunchRecord {
        launch: launch.clone(),
        profile: ExecutionProfile::default(),
    };
    match record.encode().map(|bytes| LaunchRecord::decode(&bytes)) {
        Ok(Ok(decoded)) if decoded == record => {}
        other => return Some(format!("the launch record does not round-trip: {other:?}")),
    }
    let (_, _, lines) = run(&compiled, &launch);
    if lines.len() != ops.len() {
        return Some(format!(
            "{} operations printed {} lines: {lines:?}",
            ops.len(),
            lines.len()
        ));
    }
    if let Some(why) = ops
        .iter()
        .zip(&lines)
        .find_map(|(op, line)| out_of_scope(*op, line, grants))
    {
        return Some(why);
    }
    let mut rng = Rng(seed);
    let more = wider(&mut rng, grants);
    match derive(&compiled, &flags(&more)) {
        Ok(widened) => {
            let (_, _, after) = run(&compiled, &widened);
            if let Some((op, (before, after))) = ops
                .iter()
                .zip(lines.iter().zip(&after))
                .find(|(op, (before, after))| !op.refused(before) && before != after)
            {
                return Some(format!(
                    "{op:?} answered `{before}` under {:?} and `{after}` under the wider {:?}",
                    flags(grants),
                    flags(&more)
                ));
            }
        }
        Err(why) => {
            return Some(format!(
                "{:?} was admitted and the wider {:?} refused: {why}",
                flags(grants),
                flags(&more)
            ));
        }
    }
    for flag in flags(grants) {
        for _ in 0..3 {
            let noisy = mutated(&mut rng, &flag);
            if let Err(why) = reads_as_written(&compiled, &noisy) {
                return Some(why);
            }
        }
    }
    None
}

fn assert_scoped(cases: usize) {
    let counts = per_seed(SEEDS, |seed| {
        let mut rng = Rng(seed ^ 0x4341_5053);
        let (mut scoped, mut admitted) = (0, 0);
        for case in 0..cases {
            let ops: Vec<Op> = (0..2 + rng.below(6))
                .map(|_| Op::generate(&mut rng))
                .collect();
            let grants = generate_grants(&mut rng, &required(&ops));
            let check = seed.wrapping_mul(31).wrapping_add(case as u64);
            if let Some(why) = violation(&ops, &grants, check) {
                let kind: String = why.chars().take(24).collect();
                let smallest = shrink::smallest(&ops, |kept| {
                    violation(kept, &grants, check).is_some_and(|again| again.starts_with(&kind))
                });
                let why = violation(&smallest, &grants, check).unwrap_or(why);
                panic!(
                    "seed {seed}, case {case}: {why}\n--- grants\n{:?}\n--- program\n{}",
                    flags(&grants),
                    source(&smallest)
                );
            }
            scoped += usize::from(grants.iter().any(|grant| grant.target.is_some()));
            admitted += usize::from(
                ops.iter()
                    .all(|op| grants.iter().any(|grant| within(op.effect(), grant.effect))),
            );
        }
        (scoped, admitted)
    });
    let scoped: usize = counts.iter().map(|(scoped, _)| scoped).sum();
    let admitted: usize = counts.iter().map(|(_, admitted)| admitted).sum();
    eprintln!(
        "capabilities: {scoped} of {} generated launches held a scoped grant, {admitted} were admitted",
        SEEDS.len() * cases
    );
}

#[test]
fn generated_launches_grant_exactly_their_scopes() {
    assert_scoped(SAMPLE_CASES);
}

#[test]
#[ignore = "long capability soak"]
fn generated_launches_grant_exactly_their_scopes_in_a_larger_corpus() {
    assert_scoped(80);
}
