use std::cell::RefCell;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;

use serde::Deserialize;
use serde_json::{Value as Json, json};
use wizexec::authority::{Allowance, AuditDriver, AuditLog, Launch};
use wizexec::execution::ExecutionProfile;
use wizexec::interp::report::render_with;
use wizexec::runtime::{ProductionDriver, RuntimeDriver};
use wizhost::run::{allowance_error, warn_unconfined_child};
use wizhost::{ExecutionArgs, audit, console, fail};
use wizir::code::Program;
use wizir::image::{MAX_IMAGE_BYTES, decode};
use wizvm::{MainState, Vm};

use super::Module;

#[derive(clap::Args)]
pub(super) struct Args {
    #[arg(long)]
    allow: Vec<String>,
    #[arg(long)]
    deny_all: bool,
    #[command(flatten)]
    execution: ExecutionArgs,
    #[arg(long)]
    audit: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    bytes: usize,
    start: Option<usize>,
    source: String,
    #[serde(default)]
    manifest: Option<Json>,
}

struct Session {
    allowance: Allowance,
    profile: ExecutionProfile,
    state: MainState,
    previous: Option<Program>,
    seed: u64,
    audit: Option<AuditLog>,
    manifest: Option<Json>,
}

struct Transcript(Rc<RefCell<Vec<u8>>>);

impl Write for Transcript {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn run(args: &Args) -> ExitCode {
    let profile = match args.execution.profile() {
        Ok(profile) => profile,
        Err(error) => return fail(false, error),
    };
    let allowance = match Allowance::parse(&args.allow, args.deny_all) {
        Ok(allowance) => allowance,
        Err(error) => {
            return failure(&allowance_error(&error));
        }
    };
    if args.allow.iter().any(|grant| grant.starts_with("native:")) {
        return failure("a session holds no lock, so a native binding cannot be granted");
    }
    if let Err(error) = warn_unconfined_child(allowance.mode(), allowance.permits("process")) {
        return error.exit_code();
    }
    let mut session = Session {
        audit: args
            .audit
            .as_ref()
            .map(|_| AuditLog::new(allowance.mode(), &[] as &[Module<'_>])),
        allowance,
        profile,
        state: MainState::default(),
        previous: None,
        seed: wizexec::runtime::fresh_seed(),
        manifest: None,
    };
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let stdout = io::stdout();
    let mut output = stdout.lock();
    if let Err(error) = reply(&mut output, true, "") {
        return failure(&format!("session reply: {error}"));
    }
    loop {
        let header = match frame(&mut input, MAX_IMAGE_BYTES) {
            Ok(Some(header)) => header,
            Ok(None) => break,
            Err(error) => return failure(&format!("session header: {error}")),
        };
        let entry: Entry = match serde_json::from_slice(&header) {
            Ok(entry) => entry,
            Err(error) => return failure(&format!("session header: {error}")),
        };
        if entry.bytes > MAX_IMAGE_BYTES {
            return failure("the session image exceeds the image limit");
        }
        let mut image = vec![0; entry.bytes];
        if let Err(error) = input.read_exact(&mut image) {
            return failure(&format!("session image: {error}"));
        }
        let answer = session.entry(entry, &image);
        if let Err(error) = reply(&mut output, answer.0, &answer.1) {
            return failure(&format!("session reply: {error}"));
        }
    }
    if let (Some(path), Some(log)) = (args.audit.as_deref(), session.audit) {
        let Some(manifest) = session.manifest else {
            return failure("an audited session has no initial manifest");
        };
        if let Err(error) = audit::write(path, &log.report(manifest)) {
            return fail(false, error);
        }
    }
    ExitCode::SUCCESS
}

fn frame(input: &mut impl Read, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let mut size = [0; 4];
    if input.read(&mut size[..1])? == 0 {
        return Ok(None);
    }
    input.read_exact(&mut size[1..])?;
    let size = u32::from_le_bytes(size) as usize;
    if size == 0 {
        return Ok(None);
    }
    if size > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame is too large",
        ));
    }
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes)?;
    Ok(Some(bytes))
}

fn reply(output: &mut impl Write, accepted: bool, text: &str) -> io::Result<()> {
    let bytes = serde_json::to_vec(&json!({"accepted": accepted, "text": text}))
        .map_err(io::Error::other)?;
    let size = u32::try_from(bytes.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "reply is too large"))?;
    output.write_all(&size.to_le_bytes())?;
    output.write_all(&bytes)?;
    output.flush()
}

fn failure(message: &str) -> ExitCode {
    console::exit(console::eoutln!("error: {message}"), ExitCode::FAILURE)
}

impl Session {
    fn entry(&mut self, entry: Entry, image: &[u8]) -> (bool, String) {
        match self.try_entry(entry, image) {
            Ok(text) => (true, text),
            Err(text) => (false, text),
        }
    }

    fn try_entry(&mut self, entry: Entry, image: &[u8]) -> Result<String, String> {
        let program = decode(image).map_err(rejected)?;
        let main = program
            .main_fn()
            .ok_or_else(|| rejected("a session image has no main"))?;
        let body_id = program
            .fn_body(main)
            .ok_or_else(|| rejected("a session main has no body"))?;
        let body = program.body(body_id);
        if body.persistent as usize > body.registers as usize
            || !program
                .locations
                .parts()
                .any(|(path, source)| path == "repl.wzi" && source == entry.source)
        {
            return Err(rejected("the session image does not match its source"));
        }
        if self.audit.is_some() && !entry.manifest.as_ref().is_some_and(Json::is_object) {
            return Err(rejected("the session entry needs a static audit manifest"));
        }
        let launch = match Launch::derive(&program, &self.allowance) {
            Ok(launch) => launch,
            Err(refusal) => {
                return Err(format!("{}\n", refusal.withheld.explain_session()));
            }
        };
        if let Some(previous) = &self.previous {
            wizir::session::verify_successor(previous, &program).map_err(rejected)?;
        }
        let from = match entry.start {
            None => None,
            Some(start) => {
                if start > entry.source.len() || !entry.source.is_char_boundary(start) {
                    return Err(rejected("the session suffix is outside its source"));
                }
                body.spans
                    .iter()
                    .position(|span| span.start as usize >= start)
            }
        };
        if let Some(from) = from {
            wizir::verify::verify_session_suffix(&program, body_id, from, &self.state.occupied())
                .map_err(rejected)?;
        }
        let text = if let Some(from) = from {
            let transcript = Rc::new(RefCell::new(Vec::new()));
            let mut stdout = Transcript(Rc::clone(&transcript));
            let mut stderr = Transcript(Rc::clone(&transcript));
            let mut driver = ProductionDriver::new(
                vec!["repl".to_string()],
                self.seed,
                &mut stdout,
                &mut stderr,
            )
            .without_stdin();
            let mut audited;
            let observed: &mut dyn RuntimeDriver = match self.audit.as_mut() {
                Some(log) => {
                    let units = modules(&program);
                    log.learn(&units);
                    log.grown(&launch, program.world.fns[main.0 as usize].module);
                    audited = AuditDriver::new(&mut driver, log);
                    &mut audited
                }
                None => &mut driver,
            };
            let outcome = Vm::start(&program, observed, self.profile)
                .map_err(rejected)?
                .resume_main(
                    from,
                    &self.state,
                    body.persistent as usize,
                    body.module,
                    body.span,
                );
            let _ = driver.finish();
            let printed = String::from_utf8_lossy(&transcript.borrow()).into_owned();
            match outcome {
                Ok(state) => {
                    self.state = state;
                    printed
                }
                Err(panic) => {
                    return Err(format!(
                        "{printed}{}\n",
                        render_with(&panic, &program.locations)
                    ));
                }
            }
        } else {
            String::new()
        };
        if let Some(manifest) = entry.manifest {
            self.manifest = Some(manifest);
        }
        self.previous = Some(program);
        Ok(text)
    }
}

fn modules(program: &Program) -> Vec<Module<'_>> {
    program
        .world
        .modules
        .iter()
        .skip(wizir::language::std_modules())
        .zip(program.locations.parts())
        .map(|(name, (path, source))| Module { name, path, source })
        .collect()
}

fn rejected(error: impl std::fmt::Display) -> String {
    format!("error: {error}\n")
}
