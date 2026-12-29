//! `[E-*]` of `docs/formal/core.md`: a checked program as the Core terms the oracle runs.
//! It reads what the program says, never the checker's ownership products (`drops`,
//! `unwind_drops`, `pre_call_drops`, `writeback_drops`, `linear_temps`, `linear_exprs`,
//! `linear_pats`): the machine derives every cleanup from its own store and the rules.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::Path;
use std::rc::Rc;

use wizc::ast::{self, ExprKind, PatKind, StmtKind, StrPart};
use wizc::check::traits::{Trait, TraitSet};
use wizc::check::types::{InterfaceId, MAX_TYPE_NODES, Ty, display};
use wizc::check::world::{BoundWitness, ConformanceInfo, ParamSig, World};
use wizc::check::{
    ArgSource, CallRes, CallTarget, CaptureSource, Checked, IndexKind, ModuleTables, NameRes,
    PatRes,
};
use wizc::project::ModuleData;
use wizcore::machine::{net, process};
use wizcore::term::{
    Access, Align, Arg, ArgKind, Arm, BinOp, Callee, Capture, Code, Constant, Ctor, Data, Domains,
    Draw, Encoding, Endian, Family, Format, FormatKind, Held, IntOp, Loop, Mint, Mode, Param, Pat,
    Place, Prim, Program, Proj, Root, Site, Stmt, T, Term, UnOp,
};
use wizcore::term::{CapabilityTypes, Closer, FileOp, FileTypes};
use wizcore::value::{Raw, RawWidth, Value, Width};
use wizcore::{Rule, foreign};
use wizexec::authority::RootGrant;
use wizir::builtin::{Builtin, CapOp};
use wizir::bytes::{self, Operation};
use wizir::ids::Close;
use wizir::ids::{ConstId, EnumId, FnId, ModuleId, StructId};
use wizir::ids::{ExprId, PatId};
use wizir::language::std_modules;
use wizir::numeric;
use wizir::numeric::{FloatKind, IntKind, Target};
use wizir::prelude::DELEGATED;
use wizir::span::Span;

pub(crate) use wizcore::machine::Refusal;

pub(crate) struct Elaborated<'checked> {
    program: Program,
    source: Elaborator<'checked>,
}

impl Elaborated<'_> {
    pub(crate) fn run(
        &mut self,
        input: &wizcore::Input,
        driver: &mut dyn wizcore::Driver,
        budget: wizcore::Budget,
    ) -> Result<wizcore::Run, wizcore::Stop> {
        wizcore::run(&mut self.program, &mut self.source, input, driver, budget)
    }

    pub(crate) fn fired(self) -> BTreeSet<Rule> {
        self.source.fired
    }
}

type Done<V> = Result<V, Refusal>;
type Instances = Vec<(Rc<[Ty]>, u32)>;

fn outside<V>(what: impl Into<String>) -> Done<V> {
    Err(Refusal::Outside(what.into()))
}

fn stuck<V>(what: impl Into<String>) -> Done<V> {
    Err(Refusal::Stuck(what.into()))
}

fn term(term: Term) -> T {
    Rc::new(term)
}

fn panic_with(text: T, site: Site) -> T {
    term(Term::Primitive(
        Prim::Panic,
        vec![Arg {
            param: 0,
            kind: ArgKind::Value(text),
        }],
        site,
    ))
}

fn unit() -> T {
    term(Term::Value(Value::unit()))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum DataKey {
    Struct(StructId),
    Resource(u32),
    Enum(EnumId),
}

/// `[E-PROGRAM]`'s typed instance a body belongs to: its function's closed type arguments, and the
/// interface bounds they meet, which its requirement calls name. A closure is in its function's instance.
#[derive(Clone)]
struct Instance<'checked> {
    theta: Rc<[Ty]>,
    defaults: Vec<&'checked [Ty]>,
    witnesses: &'checked [BoundWitness],
}

impl Instance<'_> {
    fn layers(&self) -> impl Iterator<Item = &[Ty]> + Clone {
        self.defaults
            .iter()
            .rev()
            .copied()
            .chain(std::iter::once(self.theta.as_ref()))
    }

    fn close(&self, ty: &Ty) -> Ty {
        close(ty, self.layers())
    }
}

/// The body a `Code` was asked for by, and the function instance it is when it is one.
struct Origin {
    instance: InstanceKey,
    parent: Option<u32>,
}

enum InstanceKey {
    Function(FnId, Rc<[Ty]>),
    Erased(FnId),
    Local,
}

/// One body being elaborated: its module's tables, the instance it belongs to, the next slot free
/// for elaboration's own owners, and the result `try` returns into as written. Every other type it
/// reads is closed under the instance, but whether a value moves is read from its type as written.
/// A closure body knows its captures' written types; a task's thunk moves its linear captures into
/// slots of its own.
struct Body<'checked> {
    module: ModuleId,
    key: ExprId,
    ast: &'checked ast::Module,
    tables: &'checked ModuleTables,
    instance: Instance<'checked>,
    next_slot: u32,
    result: Ty,
    constants: Vec<u32>,
    default: bool,
    captures: Vec<Option<Ty>>,
    moved: HashMap<u32, u32>,
    /// The receiver of an optional access or call: the place of the payload of its `Some`.
    bound: HashMap<ExprId, (Place, Ty)>,
}

impl Body<'_> {
    fn capture(&self, index: u32) -> Root {
        match self.moved.get(&index) {
            Some(slot) => Root::Local(*slot),
            None => Root::Capture(
                index
                    .checked_sub(self.instance.witnesses.len() as u32)
                    .expect("a value capture is not a dictionary"),
            ),
        }
    }

    fn fresh(&mut self) -> u32 {
        self.next_slot += 1;
        self.next_slot - 1
    }

    fn assignment_pattern(&mut self, target: ExprId, leaves: &mut Vec<(ExprId, u32)>) -> Pat {
        if let ExprKind::Tuple(items) = &self.ast.expr(target).kind {
            return Pat::Tuple(
                items
                    .iter()
                    .map(|item| self.assignment_pattern(*item, leaves))
                    .collect(),
            );
        }
        let slot = self.fresh();
        leaves.push((target, slot));
        Pat::temporary(slot)
    }

    fn bounds(&self) -> &[TraitSet] {
        self.tables.bodies[&self.key].param_bounds.as_slice()
    }
}

struct Elaborator<'checked> {
    checked: &'checked Checked,
    world: &'checked World,
    modules: &'checked [ModuleData],
    shown: Vec<String>,
    data: Vec<Data>,
    data_of: HashMap<DataKey, u32>,
    code: Vec<Code>,
    origins: Vec<Origin>,
    current: Option<u32>,
    code_of: HashMap<FnId, Instances>,
    erased_of: HashMap<FnId, u32>,
    jobs: VecDeque<u32>,
    consts: Vec<Constant>,
    const_of: HashMap<ConstId, Option<u32>>,
    sites: Vec<Rc<str>>,
    site_of: HashMap<(ModuleId, u32), u32>,
    fired: BTreeSet<Rule>,
}

/// Elaborate the effects and bounds of the admitted launch along with the entry.
pub(crate) fn elaborate<'checked>(
    checked: &'checked Checked,
    modules: &'checked [ModuleData],
    root: &RootGrant,
) -> Done<Elaborated<'checked>> {
    let Some(main) = checked.main_entry() else {
        return outside("no main");
    };
    if let Some(bound) = root.bounds().iter().find(|bound| {
        !matches!(
            bound.effect.as_str(),
            "fs.read" | "fs.write" | "env" | "process" | "net.connect" | "net.listen"
        )
    }) {
        return outside(format!("a scoped `{}` grant", bound.effect));
    }
    let world = checked.world();
    let mut elaborator = Elaborator {
        checked,
        world,
        modules,
        shown: shown_paths(checked, modules),
        data: Vec::new(),
        data_of: HashMap::new(),
        code: Vec::new(),
        origins: Vec::new(),
        current: None,
        code_of: HashMap::new(),
        erased_of: HashMap::new(),
        jobs: VecDeque::new(),
        consts: Vec::new(),
        const_of: HashMap::new(),
        sites: Vec::new(),
        site_of: HashMap::new(),
        fired: BTreeSet::new(),
    };
    elaborator.fire(Rule::EProgram);
    let result = elaborator.data_enum(world.result);
    let option = elaborator.data_enum(world.option);
    let range = elaborator.data_struct(world.range)?;
    let stride = match world.stride() {
        Some(stride) => Some(elaborator.data_struct(stride)?),
        None => None,
    };
    let desc = elaborator.data_enum(world.desc);
    let parse_error = elaborator.data_enum(world.parse_error);
    let fs_error = elaborator.data_enum(world.fs_error);
    let capabilities = CapabilityTypes {
        revoker: elaborator.data_struct(wizir::prelude::REVOKER)?,
        denial: elaborator.data_struct(wizir::prelude::DENIAL)?,
        enforcer: elaborator.data_enum(wizir::prelude::ENFORCER),
    };
    let files = FileTypes {
        file: elaborator.data_struct(wizir::prelude::FILE)?,
        metadata: elaborator.data_struct(wizir::prelude::METADATA)?,
        kind: elaborator.data_enum(wizir::prelude::FS_KIND),
    };
    let process = process::Types {
        child: elaborator.data_struct(wizir::prelude::CHILD)?,
        pipe: elaborator.data_struct(wizir::prelude::PIPE)?,
        identity: elaborator.data_struct(wizir::prelude::IDENTITY)?,
        status: elaborator.data_enum(wizir::prelude::STATUS),
        liveness: elaborator.data_enum(wizir::prelude::LIVENESS),
        error: elaborator.data_enum(wizir::prelude::PROCESS_ERROR),
    };
    let net = net::Types {
        socket: elaborator.data_struct(wizir::prelude::SOCKET)?,
        listener: elaborator.data_struct(wizir::prelude::LISTENER)?,
        error: elaborator.data_enum(wizir::prelude::NET_ERROR),
    };
    let fault_kind = elaborator.data_enum(world.fault_kind);
    let utf8_error = elaborator.data_struct(world.utf8_error)?;
    let domains = match world.domains {
        Some(domains) => {
            let Some(ends) = world
                .struct_info(domains.graph)
                .fields
                .iter()
                .position(|(name, _)| name == "ends")
            else {
                return stuck("a Graph with no ends in the prelude");
            };
            Some(Domains {
                arena: elaborator.data_struct(domains.arena)?,
                graph: elaborator.data_struct(domains.graph)?,
                tag: domains.tag,
                marks: domains.marks,
                values: domains.values,
                nodes: domains.nodes,
                links: domains.links,
                ends: ends as u32,
            })
        }
        None => None,
    };
    let entry = elaborator.code_for(main.function, Vec::new())?;
    elaborator.expand()?;
    elaborator.fire(Rule::GProgram);
    Ok(Elaborated {
        program: Program {
            data: std::mem::take(&mut elaborator.data),
            code: std::mem::take(&mut elaborator.code),
            consts: std::mem::take(&mut elaborator.consts),
            sites: std::mem::take(&mut elaborator.sites),
            entry,
            result,
            option,
            range,
            stride,
            desc,
            parse_error,
            fs_error,
            capabilities,
            files,
            bindings: bindings(modules)?,
            process,
            net,
            fault_kind,
            utf8_error,
            root: root.effects().iter().cloned().collect(),
            bounds: root
                .bounds()
                .iter()
                .map(|bound| (bound.effect.clone(), bound.target.clone()))
                .collect(),
            domains,
        },
        source: elaborator,
    })
}

fn native_parameter(cross: &wizir::foreign::binding::Cross) -> foreign::Parameter {
    use wizcore::foreign::Parameter;
    use wizir::foreign::binding::{Cross, Scalar};
    match cross {
        Cross::Scalar(Scalar::Bool) => Parameter::Bool,
        Cross::Scalar(Scalar::Int(kind)) => Parameter::Integer(width(*kind)),
        Cross::Scalar(Scalar::Float) => Parameter::Float,
        Cross::Scalar(Scalar::F32) => Parameter::F32,
        Cross::Scalar(Scalar::F64) => Parameter::F64,
        Cross::View { .. } => Parameter::Bytes,
        Cross::Text => Parameter::Text,
        Cross::Handle => Parameter::Handle,
        Cross::Callback(_) => Parameter::Callback,
    }
}

fn bindings(modules: &[ModuleData]) -> Done<Vec<foreign::Binding>> {
    use wizir::foreign::evidence::EvidenceClass;
    let mut bindings = Vec::new();
    for (index, module) in modules.iter().enumerate() {
        let ast = module.ast();
        for (item, declaration) in ast.items.iter().enumerate() {
            let ast::Item::Foreign(def) = declaration else {
                continue;
            };
            if def.kind == ast::ForeignKind::Component {
                if wizc::foreign::declaration::read(def, ast).is_none() {
                    return stuck("a component without a canonical declaration");
                }
                continue;
            }
            let Some(binding) = wizc::foreign::binding::read(def, ast) else {
                continue;
            };
            let trust = match binding.class {
                EvidenceClass::TrustedNative => foreign::Trust::Trusted,
                EvidenceClass::OpaqueNative => foreign::Trust::Opaque,
                _ => return outside("a binding without a native trust class"),
            };
            let functions = binding
                .functions
                .into_iter()
                .map(|function| foreign::Member {
                    name: function.name,
                    parameters: function.params.iter().map(native_parameter).collect(),
                });
            let cleanups = binding
                .resources
                .into_iter()
                .map(|resource| foreign::Member {
                    name: format!("{}.close", resource.name),
                    parameters: vec![foreign::Parameter::Handle],
                });
            bindings.push(foreign::Binding {
                module: (index + std_modules()) as u32,
                item: item as u32,
                name: binding.name,
                trust,
                twin: binding.twin.is_some(),
                members: functions.chain(cleanups).collect(),
            });
        }
    }
    Ok(bindings)
}

/// Each module shown by a path that does not depend on the checkout, as the engines show it.
fn shown_paths(checked: &Checked, modules: &[ModuleData]) -> Vec<String> {
    let entry = checked.entry().0 as usize - std_modules();
    let root = modules
        .get(entry)
        .map(|module| Path::new(&module.path))
        .filter(|path| path.is_absolute())
        .and_then(Path::parent)
        .map(|directory| {
            let package = ["src", "tests"]
                .iter()
                .any(|name| directory.file_name().is_some_and(|file| file == *name));
            match directory.parent() {
                Some(root) if package => root,
                _ => directory,
            }
        });
    modules
        .iter()
        .map(|module| {
            let path = Path::new(&module.path);
            if !path.is_absolute() {
                return module.path.clone();
            }
            match root.and_then(|root| path.strip_prefix(root).ok()) {
                Some(inside) => inside
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/"),
                None => module.name.clone(),
            }
        })
        .collect()
}

fn position(path: &str, source: &str, start: usize) -> String {
    let head = &source[..start];
    let lines =
        head.matches('\n').count() + head.matches('\r').count() - head.matches("\r\n").count();
    let line_start = head.rfind(['\n', '\r']).map_or(0, |end| end + 1);
    let column = head[line_start..].chars().count() + 1;
    format!("{path}:{}:{column}", lines + 1)
}

fn width(kind: IntKind) -> Option<Width> {
    Some(match kind {
        IntKind::I64 => return None,
        IntKind::I8 => Width::I8,
        IntKind::I16 => Width::I16,
        IntKind::I32 => Width::I32,
        IntKind::I128 => Width::I128,
        IntKind::U8 => Width::U8,
        IntKind::U16 => Width::U16,
        IntKind::U32 => Width::U32,
        IntKind::U64 => Width::U64,
        IntKind::U128 => Width::U128,
    })
}

fn raw(kind: FloatKind) -> RawWidth {
    match kind {
        FloatKind::F32 => RawWidth::F32,
        FloatKind::F64 => RawWidth::F64,
    }
}

fn integer_bits(value: numeric::Exact) -> i128 {
    let magnitude = value.magnitude();
    if value.is_negative() {
        magnitude.wrapping_neg() as i128
    } else {
        magnitude as i128
    }
}

fn integer(ty: Option<&Ty>, value: numeric::Exact) -> Done<Value> {
    match ty {
        Some(Ty::Fixed(kind)) => Ok(Value::of_integer(width(*kind), integer_bits(value))),
        Some(Ty::Raw(_)) => stuck("an integer literal typed as a float"),
        _ => match value.as_i64() {
            Some(number) => Ok(Value::Int(number)),
            None => outside("an Int literal past Int"),
        },
    }
}

fn binop(op: wizir::expr::BinOp) -> Option<BinOp> {
    Some(match op {
        wizir::expr::BinOp::Add => BinOp::Add,
        wizir::expr::BinOp::Sub => BinOp::Sub,
        wizir::expr::BinOp::Mul => BinOp::Mul,
        wizir::expr::BinOp::Div => BinOp::Div,
        wizir::expr::BinOp::Rem => BinOp::Rem,
        wizir::expr::BinOp::BitAnd => BinOp::BitAnd,
        wizir::expr::BinOp::BitOr => BinOp::BitOr,
        wizir::expr::BinOp::BitXor => BinOp::BitXor,
        wizir::expr::BinOp::Shl => BinOp::Shl,
        wizir::expr::BinOp::Shr => BinOp::Shr,
        wizir::expr::BinOp::Eq => BinOp::Eq,
        wizir::expr::BinOp::Ne => BinOp::Ne,
        wizir::expr::BinOp::Lt => BinOp::Lt,
        wizir::expr::BinOp::Le => BinOp::Le,
        wizir::expr::BinOp::Gt => BinOp::Gt,
        wizir::expr::BinOp::Ge => BinOp::Ge,
        wizir::expr::BinOp::And | wizir::expr::BinOp::Or | wizir::expr::BinOp::OrElse => {
            return None;
        }
    })
}

fn family(family: numeric::Family) -> Family {
    match family {
        numeric::Family::Checked => Family::Checked,
        numeric::Family::Wrapping => Family::Wrapping,
        numeric::Family::Saturating => Family::Saturating,
    }
}

fn int_op(op: numeric::IntOp) -> IntOp {
    match op {
        numeric::IntOp::Add => IntOp::Add,
        numeric::IntOp::Sub => IntOp::Sub,
        numeric::IntOp::Mul => IntOp::Mul,
        numeric::IntOp::Div => IntOp::Div,
        numeric::IntOp::Rem => IntOp::Rem,
        numeric::IntOp::Neg => IntOp::Neg,
        numeric::IntOp::Abs => IntOp::Abs,
        numeric::IntOp::Shl => IntOp::Shl,
        numeric::IntOp::Shr => IntOp::Shr,
        numeric::IntOp::Pow => IntOp::Pow,
    }
}

/// The primitive a builtin is, when this oracle defines it.
fn primitive(kind: Builtin) -> Done<Prim> {
    Ok(match kind {
        Builtin::Print => Prim::Print,
        Builtin::IoEprint => Prim::Eprint,
        Builtin::IoWrite => Prim::Write,
        Builtin::Panic => Prim::Panic,
        Builtin::Exit => Prim::Exit,
        Builtin::EnvArgs => Prim::Args,
        Builtin::EnvExecutable => Prim::Executable,
        Builtin::EnvVar => Prim::EnvVar,
        Builtin::FsReadText => Prim::FsRead,
        Builtin::FsWriteText => Prim::FsWrite,
        Builtin::FsReadBytes => Prim::FsReadBytes,
        Builtin::FsWriteBytes => Prim::FsWriteBytes,
        Builtin::FsExists => Prim::FsExists,
        Builtin::FsListDir => Prim::FsList,
        Builtin::FsCanonical => Prim::FsCanonical(true),
        Builtin::FsCanonicalEntry => Prim::FsCanonical(false),
        Builtin::IoIsTerminal => Prim::IsTerminal,
        Builtin::Cap(CapOp::ProcRunner) => Prim::Process(process::Op::Runner),
        Builtin::Cap(CapOp::ProcSpawn) => Prim::Process(process::Op::Spawn),
        Builtin::Cap(CapOp::ProcTakeStdin) => Prim::Process(process::Op::TakeStdin),
        Builtin::Cap(CapOp::ProcTakeStdout) => Prim::Process(process::Op::TakeStdout),
        Builtin::Cap(CapOp::ProcTakeStderr) => Prim::Process(process::Op::TakeStderr),
        Builtin::Cap(CapOp::ProcRead) => Prim::Process(process::Op::Read),
        Builtin::Cap(CapOp::ProcWrite) => Prim::Process(process::Op::Write),
        Builtin::Cap(CapOp::ProcWait) => Prim::Process(process::Op::Wait),
        Builtin::Cap(CapOp::ProcIdentity) => Prim::Process(process::Op::Identity),
        Builtin::Cap(CapOp::ProcLiveness) => Prim::Process(process::Op::Liveness),
        Builtin::Cap(CapOp::ProcTerminate) => Prim::Process(process::Op::Terminate),
        Builtin::Cap(CapOp::PipeRelease) => Prim::Process(process::Op::PipeRelease),
        Builtin::Cap(CapOp::ChildRelease) => Prim::Process(process::Op::ChildRelease),
        Builtin::Cap(CapOp::NetHost) => Prim::Net(net::Op::Host),
        Builtin::Cap(CapOp::NetName) => Prim::Net(net::Op::Name),
        Builtin::Cap(CapOp::NetConnect) => Prim::Net(net::Op::Connect),
        Builtin::Cap(CapOp::NetListen) => Prim::Net(net::Op::Listen),
        Builtin::Cap(CapOp::NetAccept) => Prim::Net(net::Op::Accept),
        Builtin::Cap(CapOp::NetRead) => Prim::Net(net::Op::Read),
        Builtin::Cap(CapOp::NetWrite) => Prim::Net(net::Op::Write),
        Builtin::Cap(CapOp::NetShutdown) => Prim::Net(net::Op::Shutdown),
        Builtin::Cap(CapOp::NetLocalPort) => Prim::Net(net::Op::LocalPort),
        Builtin::Cap(CapOp::ListenerRelease) => Prim::Net(net::Op::ListenerRelease),
        Builtin::Cap(CapOp::SocketRelease) => Prim::Net(net::Op::SocketRelease),
        Builtin::Cap(CapOp::OpenDir { write }) => Prim::Files(FileOp::OpenDir { write }),
        Builtin::Cap(CapOp::ReadText) => Prim::Files(FileOp::ReadText),
        Builtin::Cap(CapOp::WriteText) => Prim::Files(FileOp::WriteText),
        Builtin::Cap(CapOp::ReadBytes) => Prim::Files(FileOp::ReadBytes),
        Builtin::Cap(CapOp::WriteBytes) => Prim::Files(FileOp::WriteBytes),
        Builtin::Cap(CapOp::Exists) => Prim::Files(FileOp::Exists),
        Builtin::Cap(CapOp::ListDir) => Prim::Files(FileOp::ListDir),
        Builtin::Cap(CapOp::Stat) => Prim::Files(FileOp::Stat),
        Builtin::Cap(CapOp::Lstat) => Prim::Files(FileOp::Lstat),
        Builtin::Cap(CapOp::Canonical) => Prim::Files(FileOp::Canonical),
        Builtin::Cap(CapOp::CanonicalEntry) => Prim::Files(FileOp::CanonicalEntry),
        Builtin::Cap(CapOp::Mkdir) => Prim::Files(FileOp::Mkdir),
        Builtin::Cap(CapOp::MkdirAll) => Prim::Files(FileOp::MkdirAll),
        Builtin::Cap(CapOp::RemoveFile) => Prim::Files(FileOp::RemoveFile),
        Builtin::Cap(CapOp::RemoveDir) => Prim::Files(FileOp::RemoveDir),
        Builtin::Cap(CapOp::RemoveDirAll) => Prim::Files(FileOp::RemoveDirAll),
        Builtin::Cap(CapOp::RenameReplace) => Prim::Files(FileOp::RenameReplace),
        Builtin::Cap(CapOp::Replace) => Prim::Files(FileOp::Replace),
        Builtin::Cap(CapOp::OpenRead) => Prim::Files(FileOp::OpenRead),
        Builtin::Cap(CapOp::OpenEntry) => Prim::Files(FileOp::OpenEntry),
        Builtin::Cap(CapOp::OpenWrite) => Prim::Files(FileOp::OpenWrite),
        Builtin::Cap(CapOp::OpenAppend) => Prim::Files(FileOp::OpenAppend),
        Builtin::Cap(CapOp::CreateNew) => Prim::Files(FileOp::CreateNew),
        Builtin::Cap(CapOp::CreatePrivate) => Prim::Files(FileOp::CreatePrivate),
        Builtin::Cap(CapOp::FileRead) => Prim::Files(FileOp::FileRead),
        Builtin::Cap(CapOp::FileWrite) => Prim::Files(FileOp::FileWrite),
        Builtin::Cap(CapOp::FileSync) => Prim::Files(FileOp::FileSync),
        Builtin::Cap(CapOp::FileStat) => Prim::Files(FileOp::FileStat),
        Builtin::Cap(CapOp::TryLock) => Prim::Files(FileOp::TryLock),
        Builtin::Cap(CapOp::FileRelease) => Prim::Files(FileOp::FileRelease),
        Builtin::Integer(kind, op) => Prim::Integer(family(kind), int_op(op)),
        Builtin::Convert {
            to: Target::Int(kind),
            checked,
        } => Prim::Convert(width(kind), checked),
        Builtin::Convert {
            to: Target::Float,
            checked,
        } => Prim::ToFloat(checked),
        Builtin::Convert {
            to: Target::Raw(kind),
            ..
        } => Prim::ToRaw(raw(kind)),
        Builtin::ToBits => Prim::ToBits,
        Builtin::FromBits => Prim::FromBits,
        Builtin::TotalKey => Prim::TotalKey,
        Builtin::CheckedAddFloat => Prim::CheckedFloat(BinOp::Add),
        Builtin::CheckedSubFloat => Prim::CheckedFloat(BinOp::Sub),
        Builtin::CheckedMulFloat => Prim::CheckedFloat(BinOp::Mul),
        Builtin::CheckedDivFloat => Prim::CheckedFloat(BinOp::Div),
        Builtin::CheckedRemFloat => Prim::CheckedFloat(BinOp::Rem),
        Builtin::CheckedSqrt => Prim::CheckedSqrt,
        Builtin::StrParseFloat => Prim::ParseFloat,
        Builtin::StrParseFloat32 => Prim::ParseFloat32,
        Builtin::BytesNumber(access, target, endian) => Prim::Number(
            match access {
                Operation::Read => Access::Read,
                Operation::Write => Access::Write,
                Operation::Push => Access::Push,
            },
            match target {
                Target::Int(kind) => Encoding::Int(width(kind)),
                Target::Raw(kind) => Encoding::Raw(raw(kind)),
                Target::Float => return stuck("a Float at an offset"),
            },
            match endian {
                bytes::Endian::Little => Endian::Little,
                bytes::Endian::Big => Endian::Big,
            },
        ),
        Builtin::Sqrt => Prim::Sqrt,
        Builtin::AbsInt | Builtin::AbsFloat => Prim::Abs,
        Builtin::MinInt | Builtin::MinFloat => Prim::Min,
        Builtin::MaxInt | Builtin::MaxFloat => Prim::Max,
        Builtin::MapNew => Prim::MapNew,
        Builtin::MapLen => Prim::MapLen,
        Builtin::MapContainsKey => Prim::MapContainsKey,
        Builtin::MapRemove => Prim::MapRemove,
        Builtin::MapKeys => Prim::MapKeys,
        Builtin::MapValues => Prim::MapValues,
        Builtin::MapFirst => Prim::MapFirst,
        Builtin::SetNew => Prim::SetNew,
        Builtin::SetAdd => Prim::SetAdd,
        Builtin::SetRemove => Prim::SetRemove,
        Builtin::SetLen => Prim::SetLen,
        Builtin::SetContains => Prim::SetContains,
        Builtin::SetUnion => Prim::SetUnion,
        Builtin::SetIntersect => Prim::SetIntersect,
        Builtin::SetDifference => Prim::SetDifference,
        Builtin::DequeNew => Prim::DequeNew,
        Builtin::DequePushFront => Prim::DequePushFront,
        Builtin::DequePushBack => Prim::DequePushBack,
        Builtin::DequePopFront => Prim::DequePopFront,
        Builtin::DequePopBack => Prim::DequePopBack,
        Builtin::DequeFront => Prim::DequeFront,
        Builtin::DequeBack => Prim::DequeBack,
        Builtin::DequeLen => Prim::DequeLen,
        Builtin::HeapNew => Prim::HeapNew,
        Builtin::HeapPush => Prim::HeapPush,
        Builtin::HeapPop => Prim::HeapPop,
        Builtin::HeapPeek => Prim::HeapPeek,
        Builtin::HeapLen => Prim::HeapLen,
        Builtin::StrSlice => Prim::StrSlice,
        Builtin::StrByteSlice => Prim::StrByteSlice,
        Builtin::BytesNew => Prim::BytesNew,
        Builtin::IoReadLine => Prim::ReadLine,
        Builtin::IoReadBytes => Prim::ReadBytes,
        Builtin::IoReadUntil => Prim::ReadUntil,
        Builtin::IoWriteBytes => Prim::WriteBytes,
        Builtin::IoFlush => Prim::Flush,
        Builtin::TimeMonotonicMs => Prim::Monotonic,
        Builtin::TimeNowMs => Prim::Now,
        Builtin::TimeSleepMs => Prim::Sleep,
        Builtin::RandomInt => Prim::RandomInt,
        Builtin::RandomFloat => Prim::RandomFloat,
        Builtin::Cap(CapOp::IoConsole) => Prim::Mint(Mint::Console),
        Builtin::Cap(CapOp::EnvVars) => Prim::Mint(Mint::Vars),
        Builtin::Cap(CapOp::TimeClock) => Prim::Mint(Mint::Clock),
        Builtin::Cap(CapOp::RandomSource) => Prim::Mint(Mint::Source),
        Builtin::Cap(CapOp::SecretsSource) => Prim::Mint(Mint::Secrets),
        Builtin::Cap(CapOp::SecretToken { source }) => Prim::SecretDraw(Draw::Token, source),
        Builtin::Cap(CapOp::SecretBytes { source }) => Prim::SecretDraw(Draw::Bytes, source),
        Builtin::Cap(CapOp::SecretInt { source }) => Prim::SecretDraw(Draw::Int, source),
        Builtin::Cap(CapOp::IoPrint) => Prim::Through(Held::Print),
        Builtin::Cap(CapOp::IoEprint) => Prim::Through(Held::Eprint),
        Builtin::Cap(CapOp::IoWrite) => Prim::Through(Held::Write),
        Builtin::Cap(CapOp::IoWriteBytes) => Prim::Through(Held::WriteBytes),
        Builtin::Cap(CapOp::IoFlush) => Prim::Through(Held::Flush),
        Builtin::Cap(CapOp::IoReadLine) => Prim::Through(Held::ReadLine),
        Builtin::Cap(CapOp::IoReadBytes) => Prim::Through(Held::ReadBytes),
        Builtin::Cap(CapOp::IoReadUntil) => Prim::Through(Held::ReadUntil),
        Builtin::Cap(CapOp::IoIsTerminal) => Prim::Through(Held::IsTerminal),
        Builtin::Cap(CapOp::TimeNow) => Prim::Through(Held::Now),
        Builtin::Cap(CapOp::TimeMonotonic) => Prim::Through(Held::Monotonic),
        Builtin::Cap(CapOp::TimeSleep) => Prim::Through(Held::Sleep),
        Builtin::Cap(CapOp::RandomInt) => Prim::Through(Held::RandomInt),
        Builtin::Cap(CapOp::RandomFloat) => Prim::Through(Held::RandomFloat),
        Builtin::Cap(CapOp::EnvOnly) => Prim::EnvOnly,
        Builtin::Cap(CapOp::EnvGet) => Prim::EnvGet,
        Builtin::Cap(CapOp::EnvNames) => Prim::EnvNames,
        Builtin::Cap(CapOp::Receive) => Prim::Receive,
        Builtin::Cap(CapOp::Revocable) => Prim::Revocable,
        Builtin::Cap(CapOp::Revoke) => Prim::Revoke,
        Builtin::Cap(CapOp::SecretWrap) => Prim::SecretWrap,
        Builtin::Cap(CapOp::SecretWrapBytes) => Prim::SecretWrapBytes,
        Builtin::Cap(CapOp::SecretEqual) => Prim::SecretEqual,
        Builtin::Cap(CapOp::SecretExpose) => Prim::SecretExpose,
        Builtin::Cap(CapOp::SecretExposeBytes) => Prim::SecretExposeBytes,
        Builtin::BytesLen => Prim::BytesLen,
        Builtin::BytesGet => Prim::BytesGet,
        Builtin::BytesPush => Prim::BytesPush,
        Builtin::BytesConcat => Prim::BytesConcat,
        Builtin::ListToBytes => Prim::ListToBytes,
        Builtin::StrEncodeUtf8 => Prim::EncodeUtf8,
        Builtin::BytesDecodeUtf8 => Prim::DecodeUtf8,
        Builtin::StrCodePoint => Prim::StrCodePoint,
        Builtin::StrParseInt => Prim::StrParseInt,
        Builtin::CountOnes => Prim::CountOnes,
        Builtin::ListNew => Prim::ListNew,
        Builtin::ListPush => Prim::ListPush,
        Builtin::ListPop => Prim::ListPop,
        Builtin::ListLen => Prim::ListLen,
        Builtin::ListContains => Prim::ListContains,
        Builtin::ListSwap => Prim::ListSwap,
        Builtin::ListSort => Prim::ListSort,
        Builtin::ListSorted => Prim::ListSorted,
        Builtin::ListGet => Prim::ListGet,
        Builtin::ListJoin => Prim::ListJoin,
        Builtin::ListConcat => Prim::ListConcat,
        Builtin::ListIndexOf => Prim::ListIndexOf,
        Builtin::ListMin => Prim::ListMin,
        Builtin::ListMax => Prim::ListMax,
        Builtin::ListInsertionPoint => Prim::ListInsertionPoint,
        Builtin::StrLen => Prim::StrLen,
        Builtin::StrByteCount => Prim::StrByteCount,
        Builtin::StrChars => Prim::StrChars,
        Builtin::StrLines => Prim::StrLines,
        Builtin::StrSplit => Prim::StrSplit,
        Builtin::StrTrim => Prim::StrTrim,
        Builtin::StrContains => Prim::StrContains,
        Builtin::StrStartsWith => Prim::StrStartsWith,
        Builtin::StrEndsWith => Prim::StrEndsWith,
        Builtin::StrReplace => Prim::StrReplace,
        Builtin::StrToUpper => Prim::StrToUpper,
        Builtin::StrToLower => Prim::StrToLower,
        Builtin::StrRepeat => Prim::StrRepeat,
        Builtin::StrIsAsciiDigit => Prim::StrIsAsciiDigit,
        Builtin::StrIsAsciiAlpha => Prim::StrIsAsciiAlpha,
        Builtin::StrIsAsciiAlphanumeric => Prim::StrIsAsciiAlphanumeric,
        Builtin::StrIsAsciiSpace => Prim::StrIsAsciiSpace,
        Builtin::StrIsAlpha => Prim::StrIsAlpha,
        Builtin::StrIsSpace => Prim::StrIsSpace,
        Builtin::IntCharacter => Prim::IntCharacter,
        Builtin::OptUnwrap => Prim::OptUnwrap,
        Builtin::OptIsSome => Prim::OptIsSome,
        Builtin::OptIsNone => Prim::OptIsNone,
        Builtin::ResUnwrap => Prim::ResUnwrap,
        Builtin::ResUnwrapOr => Prim::ResUnwrapOr,
        Builtin::ResIsOk => Prim::ResIsOk,
        Builtin::ResIsErr => Prim::ResIsErr,
        Builtin::ChanNew => Prim::ChanNew,
        Builtin::ChanSend => Prim::ChanSend,
        Builtin::ChanReceive => Prim::ChanReceive,
        Builtin::ChanClose => Prim::ChanClose,
        Builtin::TaskJoin => Prim::TaskJoin,
        Builtin::TaskCancel => Prim::TaskCancel,
        Builtin::FaultKind => Prim::FaultKind,
        Builtin::FaultMessage => Prim::FaultMessage,
        Builtin::FaultSummary => Prim::FaultSummary,
        Builtin::FaultReport => Prim::FaultReport,
        Builtin::FaultSite => Prim::FaultSite,
        Builtin::FaultRestarts => Prim::FaultRestarts,
        Builtin::FaultSuppressed => Prim::FaultSuppressed,
        Builtin::FaultPropagate => Prim::FaultPropagate,
        other => return outside(format!("builtin {other}")),
    })
}

fn substitute(ty: &Ty, args: &[Ty]) -> Ty {
    close(ty, std::iter::once(args))
}

fn head<'ty>(mut ty: &'ty Ty, layers: &mut impl Iterator<Item = &'ty [Ty]>) -> Option<&'ty Ty> {
    while let Ty::Param(index) = ty {
        let Some(args) = layers.next() else { break };
        ty = args.get(*index as usize)?;
    }
    Some(ty)
}

fn close<'ty>(ty: &'ty Ty, mut layers: impl Iterator<Item = &'ty [Ty]> + Clone) -> Ty {
    let Some(ty) = head(ty, &mut layers) else {
        return Ty::Error;
    };
    if layers.clone().next().is_none() {
        return ty.clone();
    }
    let inner = |item: &'ty Ty| close(item, layers.clone());
    let each = |items: &'ty [Ty]| items.iter().map(&inner).collect();
    match ty {
        Ty::Tuple(items) => Ty::Tuple(each(items)),
        Ty::List(item) => Ty::List(Box::new(inner(item))),
        Ty::Deque(item) => Ty::Deque(Box::new(inner(item))),
        Ty::Set(item) => Ty::Set(Box::new(inner(item))),
        Ty::Heap(item) => Ty::Heap(Box::new(inner(item))),
        Ty::Task(item) => Ty::Task(Box::new(inner(item))),
        Ty::Chan(item) => Ty::Chan(Box::new(inner(item))),
        Ty::Map(key, value) => Ty::Map(Box::new(inner(key)), Box::new(inner(value))),
        Ty::Fn(params, result, row) => Ty::Fn(each(params), Box::new(inner(result)), row.clone()),
        Ty::Struct(id, inner) => Ty::Struct(*id, each(inner)),
        Ty::Enum(id, inner) => Ty::Enum(*id, each(inner)),
        other => other.clone(),
    }
}

/// Binds the parameters `pattern` names so that it becomes `ty`; a function type's row is not compared.
fn matches(pattern: &Ty, ty: &Ty, bound: &mut [Option<Ty>]) -> bool {
    let all = |patterns: &[Ty], types: &[Ty], bound: &mut [Option<Ty>]| {
        patterns.len() == types.len()
            && patterns
                .iter()
                .zip(types)
                .all(|(pattern, ty)| matches(pattern, ty, bound))
    };
    match (pattern, ty) {
        (Ty::Param(index), _) => match bound.get_mut(*index as usize) {
            Some(Some(already)) => already == ty,
            Some(slot) => {
                *slot = Some(ty.clone());
                true
            }
            None => false,
        },
        (Ty::Tuple(patterns), Ty::Tuple(types)) => all(patterns, types, bound),
        (Ty::List(pattern), Ty::List(ty))
        | (Ty::Set(pattern), Ty::Set(ty))
        | (Ty::Deque(pattern), Ty::Deque(ty))
        | (Ty::Heap(pattern), Ty::Heap(ty))
        | (Ty::Task(pattern), Ty::Task(ty))
        | (Ty::Chan(pattern), Ty::Chan(ty)) => matches(pattern, ty, bound),
        (Ty::Map(key, value), Ty::Map(found_key, found_value)) => {
            matches(key, found_key, bound) && matches(value, found_value, bound)
        }
        (Ty::Fn(params, result, _), Ty::Fn(found_params, found_result, _)) => {
            all(params, found_params, bound) && matches(result, found_result, bound)
        }
        (Ty::Struct(id, patterns), Ty::Struct(found, types)) if id == found => {
            all(patterns, types, bound)
        }
        (Ty::Enum(id, patterns), Ty::Enum(found, types)) if id == found => {
            all(patterns, types, bound)
        }
        _ => pattern == ty,
    }
}

fn children(ty: &Ty) -> Vec<&Ty> {
    match ty {
        Ty::Tuple(items) | Ty::Struct(_, items) | Ty::Enum(_, items) => items.iter().collect(),
        Ty::List(item)
        | Ty::Set(item)
        | Ty::Deque(item)
        | Ty::Heap(item)
        | Ty::Task(item)
        | Ty::Chan(item) => vec![item],
        Ty::Map(key, value) => vec![key, value],
        Ty::Fn(params, result, _) => params.iter().chain([&**result]).collect(),
        _ => Vec::new(),
    }
}

fn has_param(ty: &Ty) -> bool {
    let mut pending = vec![ty];
    while let Some(part) = pending.pop() {
        if matches!(part, Ty::Param(_)) {
            return true;
        }
        pending.extend(children(part));
    }
    false
}

fn exceeds_instance<'ty>(ty: &'ty Ty, layers: impl Iterator<Item = &'ty [Ty]> + Clone) -> bool {
    let mut pending = vec![(ty, layers)];
    for _ in 0..MAX_TYPE_NODES {
        let Some((part, mut remaining)) = pending.pop() else {
            return false;
        };
        let Some(closed) = head(part, &mut remaining) else {
            continue;
        };
        pending.extend(
            children(closed)
                .into_iter()
                .map(|child| (child, remaining.clone())),
        );
    }
    !pending.is_empty()
}

fn modes(params: &[ParamSig]) -> Vec<Mode> {
    params
        .iter()
        .map(|param| {
            if param.inout {
                Mode::Inout
            } else if param.read {
                Mode::Read
            } else {
                Mode::Value
            }
        })
        .collect()
}

impl wizcore::machine::Instantiate for Elaborator<'_> {
    fn instantiate(&mut self, program: &mut Program, code: u32) -> Done<()> {
        self.jobs.push_back(code);
        self.exchange(program);
        let result = self.expand();
        self.exchange(program);
        result
    }
}

impl<'checked> Elaborator<'checked> {
    fn exchange(&mut self, program: &mut Program) {
        std::mem::swap(&mut self.data, &mut program.data);
        std::mem::swap(&mut self.code, &mut program.code);
        std::mem::swap(&mut self.consts, &mut program.consts);
        std::mem::swap(&mut self.sites, &mut program.sites);
    }

    fn expand(&mut self) -> Done<()> {
        while let Some(code) = self.jobs.pop_front() {
            self.current = Some(code);
            let (id, theta) = match &self.origins[code as usize].instance {
                InstanceKey::Function(id, theta) => (*id, Rc::clone(theta)),
                InstanceKey::Erased(id) => (
                    *id,
                    (0..self.world.fn_info(*id).generics)
                        .map(Ty::Param)
                        .collect::<Vec<_>>()
                        .into(),
                ),
                InstanceKey::Local => return stuck("a deferred body without a function instance"),
            };
            self.function(id, theta, code as usize)?;
        }
        self.current = None;
        Ok(())
    }

    fn fire(&mut self, rule: Rule) {
        self.fired.insert(rule);
    }

    fn ast(&self, module: ModuleId) -> &'checked ast::Module {
        self.modules[module.0 as usize - std_modules()].ast()
    }

    fn site(&mut self, module: ModuleId, span: Span) -> Site {
        if let Some(site) = self.site_of.get(&(module, span.start)) {
            return Site(*site);
        }
        let index = module.0 as usize - std_modules();
        let unit = &self.modules[index];
        let start = span.start as usize;
        let shown = position(&self.shown[index], &unit.source, start);
        self.sites.push(Rc::from(shown));
        let site = self.sites.len() as u32 - 1;
        self.site_of.insert((module, span.start), site);
        Site(site)
    }

    /// `Linear(tau)` of `[S-TRAITS]` for a type as the body writes it, computed from `Delta`: a
    /// resource, a `resource T` whatever its instance, or anything that can hold one. A default is
    /// written under its own function's parameters, so its types are read closed.
    fn linear(&mut self, body: &Body<'checked>, ty: &Ty) -> bool {
        self.fire(Rule::EType);
        self.fire(Rule::GType);
        if body.default {
            self.linear_in(&body.instance.close(ty), &[], &mut Vec::new())
        } else {
            self.linear_in(ty, body.bounds(), &mut Vec::new())
        }
    }

    fn linear_in(&self, ty: &Ty, bounds: &[TraitSet], seen: &mut Vec<Ty>) -> bool {
        match ty {
            Ty::Param(index) => !bounds
                .get(*index as usize)
                .is_some_and(|bounds| bounds.contains(&Trait::Copy)),
            Ty::Tuple(items) => items.iter().any(|item| self.linear_in(item, bounds, seen)),
            Ty::Task(_) => true,
            Ty::List(item) | Ty::Deque(item) | Ty::Map(_, item) => {
                self.linear_in(item, bounds, seen)
            }
            Ty::Struct(id, args) => {
                let info = self.world.struct_info(*id);
                if info.resource {
                    return true;
                }
                if seen.contains(ty) {
                    return false;
                }
                seen.push(ty.clone());
                info.fields
                    .iter()
                    .any(|(_, field)| self.linear_in(&substitute(field, args), bounds, seen))
            }
            Ty::Enum(id, args) => {
                if seen.contains(ty) {
                    return false;
                }
                seen.push(ty.clone());
                self.world
                    .enum_info(*id)
                    .variants
                    .iter()
                    .any(|(_, payload)| {
                        payload
                            .iter()
                            .any(|field| self.linear_in(&substitute(field, args), bounds, seen))
                    })
            }
            _ => false,
        }
    }

    fn copy(&mut self, body: &Body<'checked>, ty: Option<&Ty>) -> bool {
        ty.is_none_or(|ty| !self.linear(body, ty))
    }

    fn data_struct(&mut self, id: StructId) -> Done<u32> {
        self.struct_instance(id, None)
    }

    fn struct_instance(&mut self, id: StructId, ty: Option<&Ty>) -> Done<u32> {
        let info = self.world.struct_info(id);
        if info
            .close
            .is_some_and(|close| matches!(close, Close::Fn(_)))
            && ty.is_some_and(has_param)
        {
            return outside("a resource close whose type remains open");
        }
        let close = match info.close {
            Some(Close::Fn(close)) => {
                let function = self.world.fn_info(close);
                let mut bound = vec![None; function.generics as usize];
                if !bound.is_empty()
                    && !ty.is_some_and(|ty| matches(&function.params[0].ty, ty, &mut bound))
                {
                    return stuck("a resource whose close does not match its type");
                }
                let Some(theta) = bound.into_iter().collect::<Option<Vec<_>>>() else {
                    return stuck("a resource whose close leaves a type unbound");
                };
                Some(Closer::Function(self.code_for(close, theta)?))
            }
            Some(Close::Builtin(_)) => Some(match id {
                wizir::prelude::CHILD | wizir::prelude::PIPE => Closer::Process,
                wizir::prelude::SOCKET | wizir::prelude::LISTENER => Closer::Net,
                wizir::prelude::FILE => Closer::File,
                wizir::prelude::REVOKER => Closer::Revoker,
                _ => return outside("a compiler-owned resource"),
            }),
            None if info.resource => return outside("a resource without its close"),
            None => None,
        };
        let key = match close {
            Some(Closer::Function(code)) => DataKey::Resource(code),
            _ => DataKey::Struct(id),
        };
        if let Some(data) = self.data_of.get(&key) {
            return Ok(*data);
        }
        let index = self.data.len() as u32;
        self.data_of.insert(key, index);
        self.data.push(Data {
            name: Rc::from(info.name.as_str()),
            ctors: vec![Ctor {
                name: Rc::from(info.name.as_str()),
                labels: info
                    .fields
                    .iter()
                    .map(|(name, _)| Rc::from(name.as_str()))
                    .collect(),
            }],
            structure: true,
            resource: info.resource,
            close,
        });
        Ok(index)
    }

    fn data_enum(&mut self, id: EnumId) -> u32 {
        if let Some(data) = self.data_of.get(&DataKey::Enum(id)) {
            return *data;
        }
        let info = self.world.enum_info(id);
        let index = self.data.len() as u32;
        self.data_of.insert(DataKey::Enum(id), index);
        self.data.push(Data {
            name: Rc::from(info.name.as_str()),
            ctors: info
                .variants
                .iter()
                .enumerate()
                .map(|(variant, (name, _))| Ctor {
                    name: Rc::from(name.as_str()),
                    labels: info
                        .variant_labels(variant as u32)
                        .iter()
                        .map(|label| Rc::from(label.as_str()))
                        .collect(),
                })
                .collect(),
            structure: false,
            resource: false,
            close: None,
        });
        index
    }

    /// Each function has one body per closed substitution. A fresh instance on a recursive
    /// path waits until entry, so even an infinite family has a finite initial elaboration.
    fn code_for(&mut self, id: FnId, theta: Vec<Ty>) -> Done<u32> {
        if theta.len() != self.world.fn_info(id).generics as usize {
            return outside("a call whose type arguments the checker did not record");
        }
        if theta.iter().any(has_param) {
            return match self.erased_ancestor(id) {
                Some(code) => Ok(code),
                None => outside("a call whose type-dependent body remains open"),
            };
        }
        if let Some((_, code)) = self
            .code_of
            .get(&id)
            .and_then(|instances| instances.iter().find(|(args, _)| **args == *theta))
        {
            return Ok(*code);
        }
        let recursive = self.recursive(id);
        if recursive
            && theta
                .iter()
                .any(|ty| exceeds_instance(ty, std::iter::empty()))
        {
            return Ok(self.erased_for(id));
        }
        let theta: Rc<[Ty]> = theta.into();
        let code = self.declare(id, InstanceKey::Function(id, Rc::clone(&theta)));
        self.code_of.entry(id).or_default().push((theta, code));
        if !recursive {
            self.jobs.push_back(code);
        }
        Ok(code)
    }

    fn recursive(&self, id: FnId) -> bool {
        let mut asking = self.current;
        while let Some(code) = asking {
            let origin = &self.origins[code as usize];
            if matches!(origin.instance, InstanceKey::Function(function, _) | InstanceKey::Erased(function) if function == id)
            {
                return true;
            }
            asking = origin.parent;
        }
        false
    }

    fn erased_ancestor(&self, id: FnId) -> Option<u32> {
        let mut asking = self.current;
        while let Some(code) = asking {
            let origin = &self.origins[code as usize];
            if matches!(origin.instance, InstanceKey::Erased(function) if function == id) {
                return Some(code);
            }
            asking = origin.parent;
        }
        None
    }

    fn erased_for(&mut self, id: FnId) -> u32 {
        if let Some(code) = self.erased_of.get(&id) {
            return *code;
        }
        let code = self.declare(id, InstanceKey::Erased(id));
        self.erased_of.insert(id, code);
        code
    }

    fn reserve(&mut self, instance: InstanceKey, code: Code) -> u32 {
        self.code.push(code);
        self.origins.push(Origin {
            instance,
            parent: self.current,
        });
        self.code.len() as u32 - 1
    }

    fn declare(&mut self, id: FnId, instance: InstanceKey) -> u32 {
        let info = self.world.fn_info(id);
        let tables = self.checked.tables(info.module);
        let ast = self.ast(info.module);
        let mut slots = tables.bodies.get(&info.body).map_or(0, |info| info.slots);
        let params: Vec<Param> = info
            .params
            .iter()
            .zip(modes(&info.params))
            .map(|(param, mode)| {
                let slot = Self::binding_slot(tables, ast, param.pattern).unwrap_or_else(|| {
                    slots += 1;
                    slots - 1
                });
                Param { slot, mode }
            })
            .collect();
        let retiring = info.params.first().and_then(|param| match &param.ty {
            Ty::Struct(owner, _)
                if !param.inout
                    && !param.read
                    && self.world.struct_info(*owner).close == Some(Close::Fn(id)) =>
            {
                params.first().map(|param| param.slot)
            }
            _ => None,
        });
        let site = self.site(info.module, info.span);
        let end = self.site(info.module, self.ast(info.module).expr(info.body).span);
        self.reserve(
            instance,
            Code {
                name: Rc::from(info.name.as_str()),
                params,
                slots,
                body: None,
                site,
                end,
                retiring,
                entry: Vec::new(),
            },
        )
    }

    fn scope_for(
        &self,
        module: ModuleId,
        key: ExprId,
        instance: Instance<'checked>,
        result: Ty,
    ) -> Body<'checked> {
        let tables = self.checked.tables(module);
        Body {
            module,
            key,
            ast: self.ast(module),
            tables,
            instance,
            next_slot: tables.bodies.get(&key).map_or(0, |info| info.slots),
            result,
            constants: Vec::new(),
            default: false,
            captures: Vec::new(),
            moved: HashMap::new(),
            bound: HashMap::new(),
        }
    }

    fn function(&mut self, id: FnId, theta: Rc<[Ty]>, code: usize) -> Done<()> {
        let info = self.world.fn_info(id);
        let result = info.return_type.clone();
        let instance = Instance {
            theta,
            defaults: Vec::new(),
            witnesses: &info.witnesses,
        };
        let mut body = self.scope_for(info.module, info.body, instance, result);
        let mut prologue = Vec::new();
        body.next_slot = self.code[code].slots;
        for (index, param) in info.params.iter().enumerate() {
            let slot = self.code[code].params[index].slot;
            self.parameter(&mut body, param.pattern, slot, &mut prologue)?;
        }
        let span = self.ast(info.module).expr(info.body).span;
        let inner = self.expr(&mut body, info.body)?;
        let body_term = if prologue.is_empty() {
            inner
        } else {
            let at = self.site(info.module, span);
            term(Term::Block(prologue, inner, at))
        };
        self.code[code].body = Some(body_term);
        self.code[code].slots = body.next_slot;
        Ok(())
    }

    fn closure(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        instance: Instance<'checked>,
        captures: Vec<Option<Ty>>,
        thunk: bool,
    ) -> Done<Code> {
        let ast = self.ast(module);
        let ExprKind::Closure { params, body, .. } = &ast.expr(expr).kind else {
            return outside("a closure that is no closure");
        };
        let result = match self.checked.tables(module).expr_tys.get(&expr) {
            Some(Ty::Fn(_, result, _)) => (**result).clone(),
            _ => Ty::Error,
        };
        let mut scope = self.scope_for(module, expr, instance, result);
        let mut entry = Vec::new();
        if thunk {
            let dictionaries = scope.instance.witnesses.len();
            for (index, ty) in captures.iter().enumerate().skip(dictionaries) {
                if ty.as_ref().is_some_and(|ty| self.linear(&scope, ty)) {
                    let slot = scope.fresh();
                    scope.moved.insert(index as u32, slot);
                    entry.push(((index - dictionaries) as u32, slot));
                }
            }
        }
        scope.captures = captures;
        let mut slots = Vec::with_capacity(params.len());
        let mut prologue = Vec::new();
        for param in params {
            let slot = Self::binding_slot(scope.tables, scope.ast, param.pat)
                .unwrap_or_else(|| scope.fresh());
            self.parameter(&mut scope, param.pat, slot, &mut prologue)?;
            slots.push(Param {
                slot,
                mode: Mode::Value,
            });
        }
        let inner = self.expr(&mut scope, *body)?;
        let site = self.site(module, ast.expr(expr).span);
        let end = self.site(module, ast.expr(*body).span);
        let body_term = if prologue.is_empty() {
            inner
        } else {
            term(Term::Block(prologue, inner, end))
        };
        Ok(Code {
            name: Rc::from("fn(..)"),
            params: slots,
            slots: scope.next_slot,
            body: Some(body_term),
            site,
            end,
            retiring: None,
            entry,
        })
    }

    fn binding_slot(tables: &ModuleTables, ast: &ast::Module, pat: PatId) -> Option<u32> {
        if let Some(PatRes::Binding(slot)) = tables.pattern_resolutions.get(&pat)
            && matches!(ast.pat(pat).kind, PatKind::Path { args: None, .. })
        {
            return Some(*slot);
        }
        None
    }

    /// A parameter lands in its binding's slot, or in a fresh one its pattern then destructures.
    fn parameter(
        &mut self,
        body: &mut Body<'checked>,
        pat: PatId,
        slot: u32,
        prologue: &mut Vec<Stmt>,
    ) -> Done<()> {
        if Self::binding_slot(body.tables, body.ast, pat).is_some() {
            return Ok(());
        }
        let pattern = self.pattern(body, pat)?;
        let site = self.site(body.module, body.ast.pat(pat).span);
        prologue.push(Stmt::Bind(
            pattern,
            term(Term::Move(Rc::new(Place {
                root: Root::Local(slot),
                path: Vec::new(),
            }))),
            site,
        ));
        Ok(())
    }

    fn constant(&mut self, id: ConstId) -> Done<u32> {
        if let Some(constant) = self.const_of.get(&id) {
            return match constant {
                Some(index) => Ok(*index),
                None => stuck("a cyclic constant initializer"),
            };
        }
        self.const_of.insert(id, None);
        let info = self.world.const_info(id);
        let instance = Instance {
            theta: Rc::from([]),
            defaults: Vec::new(),
            witnesses: &[],
        };
        let mut body = self.scope_for(info.module, info.value, instance, Ty::Error);
        let init = self.expr(&mut body, info.value)?;
        let mut deps = Vec::new();
        for named in &body.constants {
            if let Some(constant) = self.consts.get(*named as usize) {
                for dep in &constant.deps {
                    if !deps.contains(dep) {
                        deps.push(*dep);
                    }
                }
            }
            if !deps.contains(named) {
                deps.push(*named);
            }
        }
        let index = self.consts.len() as u32;
        self.consts.push(Constant {
            init,
            slots: body.next_slot,
            deps,
        });
        self.const_of.insert(id, Some(index));
        Ok(index)
    }

    fn written<'body>(body: &'body Body<'checked>, expr: ExprId) -> Option<&'body Ty> {
        match body.bound.get(&expr) {
            Some((_, ty)) => Some(ty),
            None => body.tables.expr_tys.get(&expr),
        }
    }

    fn ty(body: &Body<'checked>, expr: ExprId) -> Option<Ty> {
        Self::written(body, expr).map(|ty| body.instance.close(ty))
    }

    fn written_args(body: &Body<'checked>, call: ExprId) -> &'checked [Ty] {
        body.tables
            .call_type_args
            .get(&call)
            .map_or(&[], Vec::as_slice)
    }

    /// `[S-ENTAIL]` (conformance) for a closed type: the one conformance of `interface` whose head
    /// matches `ty` and whose arguments instantiate to `args`, with its parameters bound, once each of
    /// its own interface bounds holds the same way. Structural bounds are the checker's (`[S-TRAITS]`).
    fn entail(
        &mut self,
        ty: &Ty,
        interface: InterfaceId,
        args: &[Ty],
    ) -> Done<(&'checked ConformanceInfo, Vec<Ty>)> {
        self.fire(Rule::SEntail);
        let world = self.world;
        let mut selected = None;
        for conformance in &world.conformances {
            if conformance.interface != Some(interface) || conformance.args.len() != args.len() {
                continue;
            }
            let Some(head) = conformance.conforming_type() else {
                continue;
            };
            let mut bound = vec![None; conformance.generics as usize];
            if !matches(&head, ty, &mut bound) {
                continue;
            }
            let Some(theta) = bound.into_iter().collect::<Option<Vec<Ty>>>() else {
                continue;
            };
            if conformance
                .args
                .iter()
                .zip(args)
                .any(|(arg, wanted)| substitute(arg, &theta) != *wanted)
            {
                continue;
            }
            if selected.is_some() {
                return stuck(format!(
                    "[S-ENTAIL] meets {ty:?} : {}{args:?} by two conformances",
                    world.interface_info(interface).name
                ));
            }
            selected = Some((conformance, theta));
        }
        let Some((conformance, theta)) = selected else {
            return stuck(format!(
                "[S-ENTAIL] meets {ty:?} : {}{args:?} by no conformance",
                world.interface_info(interface).name
            ));
        };
        for witness in &conformance.witnesses {
            let args: Vec<Ty> = witness
                .args
                .iter()
                .map(|arg| substitute(arg, &theta))
                .collect();
            self.entail(
                &substitute(&Ty::Param(witness.param), &theta),
                witness.interface,
                &args,
            )?;
        }
        Ok((conformance, theta))
    }

    /// `[E-REQUIRE]`: the function a requirement call reaches through bound `bound` of its instance,
    /// with the type arguments it is called at.
    fn requirement(
        &mut self,
        body: &Body<'checked>,
        interface: InterfaceId,
        requirement: u32,
        bound: u32,
    ) -> Done<(FnId, Vec<Ty>)> {
        self.fire(Rule::ERequire);
        let Some(witness) = body
            .instance
            .witnesses
            .get(bound as usize)
            .filter(|witness| witness.interface == interface)
        else {
            return stuck("a requirement call through a bound its function does not have");
        };
        let ty = body.instance.close(&Ty::Param(witness.param));
        let args: Vec<Ty> = witness
            .args
            .iter()
            .map(|arg| body.instance.close(arg))
            .collect();
        if has_param(&ty) || args.iter().any(has_param) {
            return outside("a requirement whose conformance depends on an open type");
        }
        let (conformance, theta) = self.entail(&ty, interface, &args)?;
        match conformance.implementations.get(requirement as usize) {
            Some(Some(function)) => Ok((*function, theta)),
            _ => stuck("a conformance with no function for a requirement"),
        }
    }

    /// The instance of `convert` from the one `ConvertsTo<to>` conformance `[S-ENTAIL]` selects for `from`.
    fn conversion(&mut self, from: &Ty, to: &Ty) -> Done<u32> {
        if has_param(from) || has_param(to) {
            return outside("a conversion whose conformance depends on an open type");
        }
        let Some(interface) = self.world.converts_to() else {
            return stuck("a try that converts with no ConvertsTo in the prelude");
        };
        let (conformance, theta) = self.entail(from, interface, std::slice::from_ref(to))?;
        match conformance.implementations.first() {
            Some(Some(function)) => self.code_for(*function, theta),
            _ => stuck("a ConvertsTo conformance with no convert"),
        }
    }

    fn expr(&mut self, body: &mut Body<'checked>, id: ExprId) -> Done<T> {
        self.fire(Rule::EExpr);
        self.fire(Rule::GTerm);
        let ast = body.ast;
        let expr = ast.expr(id);
        let site = self.site(body.module, expr.span);
        if let Some((payload, _)) = body.bound.get(&id) {
            let payload = payload.clone();
            return Ok(self.read_or_move(body, id, payload));
        }
        Ok(match &expr.kind {
            ExprKind::Missing(_) => return outside("an unparsed expression"),
            ExprKind::Hole => {
                let hole = body.tables.holes.iter().find(|hole| hole.expr == id);
                let Some(hole) = hole else {
                    return stuck("a hole the checker did not record");
                };
                let text = hole.expected.as_ref().map_or_else(
                    || "reached a hole".to_string(),
                    |ty| format!("reached a hole: `???` here has to be {ty}"),
                );
                panic_with(term(Term::Value(Value::str(&text))), site)
            }
            ExprKind::Break => term(Term::Break(site)),
            ExprKind::Continue => term(Term::Continue(site)),
            ExprKind::Return(value) => {
                let value = match value {
                    Some(value) => self.operand(body, *value)?,
                    None => unit(),
                };
                term(Term::Return(value, site))
            }
            ExprKind::Int(value) => {
                self.fire(Rule::GValue);
                let ty = Self::ty(body, id);
                if ty.as_ref().is_some_and(has_param) {
                    return outside("an integer literal whose type remains open");
                }
                term(Term::Value(integer(ty.as_ref(), *value)?))
            }
            ExprKind::Float(literal) => {
                self.fire(Rule::GValue);
                let ty = Self::ty(body, id);
                if ty.as_ref().is_some_and(has_param) {
                    return outside("a float literal whose type remains open");
                }
                term(Term::Value(match ty {
                    Some(Ty::Raw(FloatKind::F32)) => match literal.single {
                        Some(single) => Value::Raw(Raw::F32(single.to_bits())),
                        None => return stuck("a Float32 literal binary32 cannot hold"),
                    },
                    Some(Ty::Raw(FloatKind::F64)) => Value::Raw(Raw::F64(literal.double.to_bits())),
                    _ => Value::Float(literal.double),
                }))
            }
            ExprKind::Bool(value) => {
                self.fire(Rule::GValue);
                term(Term::Value(Value::Bool(*value)))
            }
            ExprKind::Str(parts) => self.string(body, parts)?,
            ExprKind::Name(_) => self.name(body, id)?,
            ExprKind::Field { base, optional, .. } => {
                if body.tables.name_resolutions.contains_key(&id) {
                    self.name(body, id)?
                } else if *optional {
                    let Some(field) = body.tables.field_resolutions.get(&id).copied() else {
                        return outside("an unresolved field");
                    };
                    let member =
                        match &Self::payload(self.world.option, Self::ty(body, *base).as_ref()) {
                            Some(Ty::Struct(owner, args)) => self
                                .world
                                .struct_info(*owner)
                                .fields
                                .get(field as usize)
                                .map(|(_, ty)| substitute(ty, args)),
                            _ => None,
                        };
                    let Some(member) = member else {
                        return outside("an optional access to no struct field");
                    };
                    let flattens = self.flattens(&member);
                    self.optional(body, id, *base, flattens, |elaborator, body| {
                        let Some(mut place) = elaborator.place(body, *base)? else {
                            return outside("an optional receiver that is not bound");
                        };
                        place.path.push(Proj::Field(field));
                        Ok(elaborator.read_or_move(body, id, place))
                    })?
                } else if let Some(place) = self.place(body, id)? {
                    self.read_or_move(body, id, place)
                } else {
                    let Some(field) = body.tables.field_resolutions.get(&id).copied() else {
                        return outside("an unresolved field");
                    };
                    if self.copy(body, Self::written(body, *base)) {
                        let base = self.expr(body, *base)?;
                        term(Term::Field(base, field, site))
                    } else {
                        self.held(body, *base, site, |elaborator, body, mut place| {
                            place.path.push(Proj::Field(field));
                            Ok(elaborator.read_or_move(body, id, place))
                        })?
                    }
                }
            }
            ExprKind::MethodCall {
                base,
                args,
                optional,
                ..
            } => {
                self.fire(Rule::ESugar);
                if *optional {
                    let returns_option = |result: &Ty| {
                        let args = Self::written_args(body, id);
                        head(
                            result,
                            &mut std::iter::once(args).chain(body.instance.layers()),
                        )
                        .filter(|ty| !matches!(ty, Ty::Param(_) | Ty::Error))
                        .map(|ty| self.flattens(ty))
                    };
                    let flattens = match body
                        .tables
                        .call_resolutions
                        .get(&id)
                        .map(|call| &call.target)
                    {
                        Some(CallTarget::Fn(function)) => {
                            returns_option(&self.world.fn_info(*function).return_type)
                        }
                        Some(CallTarget::Builtin(builtin)) => {
                            returns_option(&self.world.builtin(*builtin).return_type)
                        }
                        Some(CallTarget::Requirement {
                            interface,
                            requirement,
                            bound,
                        }) => {
                            let (function, theta) =
                                self.requirement(body, *interface, *requirement, *bound)?;
                            head(
                                &self.world.fn_info(function).return_type,
                                &mut std::iter::once(theta.as_slice()),
                            )
                            .map(|ty| self.flattens(ty))
                        }
                        Some(CallTarget::Value) => {
                            let field = body.tables.field_resolutions.get(&id).copied();
                            match (
                                field,
                                &Self::payload(self.world.option, Self::ty(body, *base).as_ref()),
                            ) {
                                (Some(field), Some(Ty::Struct(owner, args))) => self
                                    .world
                                    .struct_info(*owner)
                                    .fields
                                    .get(field as usize)
                                    .and_then(|(_, ty)| match &substitute(ty, args) {
                                        Ty::Fn(_, result, _) => Some(self.flattens(result)),
                                        _ => None,
                                    }),
                                _ => None,
                            }
                        }
                        _ => None,
                    };
                    let Some(flattens) = flattens else {
                        return outside("an optional call of no named function");
                    };
                    self.optional(body, id, *base, flattens, |elaborator, body| {
                        elaborator.call(body, id, Some(*base), None, args)
                    })?
                } else {
                    self.call(body, id, Some(*base), None, args)?
                }
            }
            ExprKind::Call { callee, args, .. } => {
                self.call(body, id, None, Some(*callee), args)?
            }
            ExprKind::Index { base, index } => {
                if let Some(place) = self.place(body, id)? {
                    self.read_or_move(body, id, place)
                } else {
                    self.held(body, *base, site, |elaborator, body, mut place| {
                        place
                            .path
                            .push(elaborator.index_projection(body, id, *index, site)?);
                        Ok(elaborator.read_or_move(body, id, place))
                    })?
                }
            }
            ExprKind::Range {
                start,
                end,
                inclusive,
            } => {
                let start = self.operand(body, *start)?;
                let end = self.operand(body, *end)?;
                term(Term::Range(start, end, *inclusive))
            }
            ExprKind::Unary { op, operand } => {
                let op = match op {
                    ast::UnOp::Neg => UnOp::Neg,
                    ast::UnOp::Not => UnOp::Not,
                    ast::UnOp::BitNot => UnOp::BitNot,
                };
                term(Term::Unary(op, self.operand(body, *operand)?, site))
            }
            ExprKind::Binary { op, lhs, rhs } => self.binary(body, id, *op, *lhs, *rhs, site)?,
            ExprKind::Chain { operands, ops } => self.chain(body, operands, ops, site)?,
            ExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let condition = self.operand(body, *condition)?;
                let then = self.expr(body, *then_branch)?;
                let otherwise = match else_branch {
                    Some(otherwise) => self.expr(body, *otherwise)?,
                    None => unit(),
                };
                term(Term::If(condition, then, otherwise))
            }
            ExprKind::Match {
                scrutinee, arms, ..
            } => {
                let scrutinee = self.operand(body, *scrutinee)?;
                let mut elaborated = Vec::with_capacity(arms.len());
                for arm in arms {
                    let pat = self.pattern(body, arm.pat)?;
                    let guard = match arm.guard {
                        Some(guard) => Some(self.operand(body, guard)?),
                        None => None,
                    };
                    elaborated.push(Arm {
                        pat,
                        guard,
                        body: self.expr(body, arm.body)?,
                        site: self.site(body.module, ast.pat(arm.pat).span),
                        end: self.site(body.module, ast.expr(arm.body).span),
                    });
                }
                term(Term::Match(scrutinee, elaborated))
            }
            ExprKind::Block(block) => self.block(body, block, site)?,
            ExprKind::Closure { .. } => self.closure_value(body, id, false)?,
            ExprKind::Try(operand) => self.try_term(body, id, *operand)?,
            ExprKind::Spawn(thunk) => {
                term(Term::Spawn(self.closure_value(body, *thunk, true)?, site))
            }
            ExprKind::Scope { body: inner } => term(Term::Scope(self.expr(body, *inner)?, site)),
            ExprKind::Supervise { policy, thunk } => {
                let policy = match policy {
                    Some(policy) => Some(self.operand(body, *policy)?),
                    None => None,
                };
                let thunk = self.closure_value(body, *thunk, true)?;
                term(Term::Supervise(policy, thunk, site))
            }
            ExprKind::List(items) => {
                let mut elaborated = Vec::with_capacity(items.len());
                for item in items {
                    elaborated.push(self.operand(body, *item)?);
                }
                term(Term::List(elaborated))
            }
            ExprKind::MapLit(pairs) => {
                let mut elaborated = Vec::with_capacity(pairs.len());
                for (key, value) in pairs {
                    let key = self.operand(body, *key)?;
                    elaborated.push((key, self.operand(body, *value)?));
                }
                term(Term::Map(elaborated, site))
            }
            ExprKind::Tuple(items) if items.is_empty() => unit(),
            ExprKind::Tuple(items) => {
                let mut elaborated = Vec::with_capacity(items.len());
                for item in items {
                    elaborated.push(self.operand(body, *item)?);
                }
                term(Term::Tuple(elaborated))
            }
        })
    }

    fn payload(option: EnumId, ty: Option<&Ty>) -> Option<Ty> {
        match ty {
            Some(Ty::Enum(found, args)) if *found == option => args.first().cloned(),
            _ => None,
        }
    }

    /// Whether an optional chain's member is itself an `Option`, which spec/03 flattens.
    fn flattens(&self, member: &Ty) -> bool {
        matches!(member, Ty::Enum(found, _) if *found == self.world.option)
    }

    /// `[E-EXPR]`'s optional field or call: one `match` on the receiver, `None => None` and
    /// `Some(x) => Some(...)` with `x` in the receiver's place, or the member itself when it is an `Option`.
    /// A linear receiver that is a place is borrowed, as the checker reads it: its `Some` is tested through a
    /// loan and the member reaches the payload in place, `p.field(0)`, the place's indices evaluated once.
    fn optional(
        &mut self,
        body: &mut Body<'checked>,
        id: ExprId,
        base: ExprId,
        flattens: bool,
        inner: impl FnOnce(&mut Self, &mut Body<'checked>) -> Done<T>,
    ) -> Done<T> {
        let option = self.world.option;
        let Some(payload) = Self::payload(option, Self::written(body, base)) else {
            return outside("an optional receiver that is no Option");
        };
        let data = self.data_enum(option);
        let site = self.site(body.module, body.ast.expr(id).span);
        let some = |value: T| {
            if flattens {
                value
            } else {
                term(Term::Ctor(data, 0, vec![(0, value)]))
            }
        };
        let none = term(Term::Ctor(data, 1, Vec::new()));
        if !self.copy(body, Self::written(body, base))
            && let Some(place) = self.place(body, base)?
            && !matches!(place.path.last(), Some(Proj::Key(..)))
        {
            let mut indices = Vec::new();
            let mut place = Self::indices_bound(body, place, &mut indices, site);
            let probe = term(Term::Primitive(
                Prim::OptIsSome,
                vec![Arg {
                    param: 0,
                    kind: ArgKind::Loan(Rc::new(place.clone())),
                }],
                site,
            ));
            place.path.push(Proj::Field(0));
            body.bound.insert(base, (place, payload));
            let value = inner(self, body);
            body.bound.remove(&base);
            let tested = term(Term::If(probe, some(value?), none));
            return Ok(term(Term::Block(indices, tested, site)));
        }
        let scrutinee = self.operand(body, base)?;
        let slot = body.fresh();
        let bound = Place {
            root: Root::Local(slot),
            path: Vec::new(),
        };
        body.bound.insert(base, (bound, payload));
        let value = inner(self, body);
        body.bound.remove(&base);
        let value = value?;
        Ok(term(Term::Match(
            scrutinee,
            vec![
                Arm {
                    pat: Pat::Ctor(data, 0, vec![Pat::temporary(slot)]),
                    guard: None,
                    body: some(value),
                    site,
                    end: site,
                },
                Arm {
                    pat: Pat::Ctor(data, 1, Vec::new()),
                    guard: None,
                    body: none,
                    site,
                    end: site,
                },
            ],
        )))
    }

    /// A temporary bound to a fresh local for the extent of `inner`, which reaches it as a place: what
    /// `inner` does not move out of it is released when that block ends (ADR-0209).
    fn held(
        &mut self,
        body: &mut Body<'checked>,
        temporary: ExprId,
        site: Site,
        inner: impl FnOnce(&mut Self, &mut Body<'checked>, Place) -> Done<T>,
    ) -> Done<T> {
        let value = self.operand(body, temporary)?;
        let slot = body.fresh();
        let place = Place {
            root: Root::Local(slot),
            path: Vec::new(),
        };
        let tail = inner(self, body, place)?;
        Ok(term(Term::Block(
            vec![Stmt::Bind(Pat::temporary(slot), value, site)],
            tail,
            site,
        )))
    }

    /// The place with each index and key it evaluates bound first to a fresh local, so the place can be
    /// formed more than once and evaluates them once.
    fn indices_bound(
        body: &mut Body<'checked>,
        mut place: Place,
        binds: &mut Vec<Stmt>,
        site: Site,
    ) -> Place {
        for proj in &mut place.path {
            let (Proj::Index(index, _) | Proj::Key(index, _)) = proj else {
                continue;
            };
            let slot = body.fresh();
            let evaluated = std::mem::replace(
                index,
                term(Term::Read(Rc::new(Place {
                    root: Root::Local(slot),
                    path: Vec::new(),
                }))),
            );
            binds.push(Stmt::Bind(Pat::temporary(slot), evaluated, site));
        }
        place
    }

    fn operand(&mut self, body: &mut Body<'checked>, id: ExprId) -> Done<T> {
        self.expr(body, id)
    }

    /// An expression in value position: `[E-PLACE]` reads a `Copy` place and moves any other.
    fn read_or_move(&mut self, body: &Body<'checked>, id: ExprId, place: Place) -> T {
        self.fire(Rule::EPlace);
        self.fire(Rule::GPlace);
        if matches!(place.path.last(), Some(Proj::Key(..))) {
            return term(Term::Read(Rc::new(place)));
        }
        if self.copy(body, Self::written(body, id)) {
            term(Term::Read(Rc::new(place)))
        } else {
            term(Term::Move(Rc::new(place)))
        }
    }

    fn name(&mut self, body: &mut Body<'checked>, id: ExprId) -> Done<T> {
        let Some(resolution) = body.tables.name_resolutions.get(&id).copied() else {
            return outside("an unresolved name");
        };
        Ok(match resolution {
            NameRes::Local(_) | NameRes::Capture(_) => {
                if body.default {
                    return outside("a default naming a local");
                }
                let place = self.place(body, id)?.expect("a local is a place");
                self.read_or_move(body, id, place)
            }
            NameRes::Const(constant) => {
                let index = self.constant(constant)?;
                body.constants.push(index);
                let site = self.site(body.module, body.ast.expr(id).span);
                term(Term::Inline(term(Term::Const(index)), site))
            }
            NameRes::Fn(function) => {
                let info = self.world.fn_info(function);
                let mut bound = vec![None; info.generics as usize];
                let fixed = match &Self::ty(body, id) {
                    _ if bound.is_empty() => true,
                    Some(Ty::Fn(params, result, _)) => {
                        params.len() == info.params.len()
                            && info
                                .params
                                .iter()
                                .zip(params)
                                .all(|(param, ty)| matches(&param.ty, ty, &mut bound))
                            && matches(&info.return_type, result, &mut bound)
                    }
                    _ => false,
                };
                let theta = bound.into_iter().collect::<Option<Vec<Ty>>>();
                let (true, Some(theta)) = (fixed, theta) else {
                    return outside(
                        "a generic function value whose type does not fix its type arguments",
                    );
                };
                self.fire(Rule::GValue);
                term(Term::Value(Value::Fn(self.code_for(function, theta)?)))
            }
            NameRes::Variant(enumeration, variant) => {
                let info = self.world.enum_info(enumeration);
                let arity = info.variants[variant as usize].1.len();
                let data = self.data_enum(enumeration);
                if arity == 0 {
                    term(Term::Ctor(data, variant, Vec::new()))
                } else {
                    let name = info.variants[variant as usize].0.clone();
                    let site = self.site(body.module, body.ast.expr(id).span);
                    self.wrapper(&name, arity, site, |fields| {
                        Term::Ctor(
                            data,
                            variant,
                            fields
                                .into_iter()
                                .enumerate()
                                .map(|(at, field)| (at as u32, field))
                                .collect(),
                        )
                    })
                }
            }
            NameRes::Builtin(builtin) => {
                let row = self.world.builtin(builtin);
                let prim = match row.written.kind {
                    Builtin::Cap(CapOp::Delegate) => {
                        return outside("a builtin whose step reads its types as a value");
                    }
                    kind => primitive(kind)?,
                };
                if row.written.first_inout || row.written.first_read {
                    return outside("a builtin that borrows its first argument as a value");
                }
                let site = self.site(body.module, body.ast.expr(id).span);
                self.wrapper(&row.written.name, row.params.len(), site, |args| {
                    Term::Primitive(
                        prim,
                        args.into_iter()
                            .enumerate()
                            .map(|(param, value)| Arg {
                                param: param as u32,
                                kind: ArgKind::Value(value),
                            })
                            .collect(),
                        site,
                    )
                })
            }
            NameRes::StructCtor(owner) => {
                let info = self.world.struct_info(owner);
                let signature = Self::ty(body, id);
                let result = match &signature {
                    Some(Ty::Fn(_, result, _)) => Some(result.as_ref()),
                    _ => None,
                };
                let data = self.struct_instance(owner, result)?;
                let site = self.site(body.module, body.ast.expr(id).span);
                self.wrapper(&info.name, info.fields.len(), site, |fields| {
                    Term::Ctor(
                        data,
                        0,
                        fields
                            .into_iter()
                            .enumerate()
                            .map(|(at, field)| (at as u32, field))
                            .collect(),
                    )
                })
            }
        })
    }

    /// A builtin or constructor named as a value: the function of `arity` parameters whose body is
    /// `body` of their values, as `[E-EXPR]`'s resolved name makes it.
    fn wrapper(
        &mut self,
        name: &str,
        arity: usize,
        site: Site,
        body: impl FnOnce(Vec<T>) -> Term,
    ) -> T {
        self.fire(Rule::GValue);
        let params = (0..arity as u32)
            .map(|slot| Param {
                slot,
                mode: Mode::Value,
            })
            .collect();
        let values = (0..arity as u32)
            .map(|slot| {
                term(Term::Move(Rc::new(Place {
                    root: Root::Local(slot),
                    path: Vec::new(),
                })))
            })
            .collect();
        let code = self.reserve(
            InstanceKey::Local,
            Code {
                name: Rc::from(name),
                params,
                slots: arity as u32,
                body: Some(term(body(values))),
                site,
                end: site,
                retiring: None,
                entry: Vec::new(),
            },
        );
        term(Term::Value(Value::Fn(code)))
    }

    fn index_projection(
        &mut self,
        body: &mut Body<'checked>,
        id: ExprId,
        index: ExprId,
        site: Site,
    ) -> Done<Proj> {
        let index = self.operand(body, index)?;
        match body.tables.index_kind.get(&id) {
            Some(IndexKind::MapKey) => Ok(Proj::Key(index, site)),
            Some(IndexKind::ListIndex | IndexKind::ListSlice) => Ok(Proj::Index(index, site)),
            _ => outside("an index without a collection type"),
        }
    }

    /// `[E-PLACE]`: a local or capture, or a projection of a place.
    fn place(&mut self, body: &mut Body<'checked>, id: ExprId) -> Done<Option<Place>> {
        if let Some((payload, _)) = body.bound.get(&id) {
            return Ok(Some(payload.clone()));
        }
        let expr = body.ast.expr(id);
        Ok(match &expr.kind {
            ExprKind::Name(_) => match body.tables.name_resolutions.get(&id) {
                Some(NameRes::Local(slot)) => Some(Place {
                    root: Root::Local(*slot),
                    path: Vec::new(),
                }),
                Some(NameRes::Capture(index)) => Some(Place {
                    root: body.capture(*index),
                    path: Vec::new(),
                }),
                _ => None,
            },
            ExprKind::Field {
                base,
                optional: false,
                ..
            } if !body.tables.name_resolutions.contains_key(&id) => {
                let Some(field) = body.tables.field_resolutions.get(&id).copied() else {
                    return outside("an unresolved field");
                };
                self.place(body, *base)?.map(|mut place| {
                    place.path.push(Proj::Field(field));
                    place
                })
            }
            ExprKind::Index { base, index }
                if body
                    .tables
                    .index_kind
                    .get(&id)
                    .is_some_and(|kind| kind.is_domain()) =>
            {
                Some(self.domain_place(body, id, *base, *index)?)
            }
            ExprKind::Index { base, .. }
                if body.tables.index_kind.get(&id) == Some(&IndexKind::ListSlice)
                    && !matches!(Self::ty(body, *base), Some(Ty::Bytes)) =>
            {
                None
            }
            ExprKind::Index { base, index } => {
                let Some(mut place) = self.place(body, *base)? else {
                    return Ok(None);
                };
                let site = self.site(body.module, expr.span);
                place
                    .path
                    .push(self.index_projection(body, id, *index, site)?);
                Some(place)
            }
            _ => None,
        })
    }

    /// `a[h]`, `g[n]` and `g[l]`: the payload of the `Some` in the slot the prelude's `slot_of` finds for
    /// the handle in the domain's `tag` and `marks`, which panics naming the place for a stale handle.
    fn domain_place(
        &mut self,
        body: &mut Body<'checked>,
        id: ExprId,
        base: ExprId,
        index: ExprId,
    ) -> Done<Place> {
        let Some(domains) = self.world.domains else {
            return stuck("a domain index with no domains in the prelude");
        };
        let Some(place) = self.place(body, base)? else {
            return outside("a domain index of a temporary");
        };
        let mut fields = Vec::with_capacity(place.path.len() + 1);
        for proj in &place.path {
            match proj {
                Proj::Field(field) => fields.push(*field),
                _ => return outside("a domain index below an index or a key"),
            }
        }
        let kind = body.tables.index_kind[&id];
        match kind {
            IndexKind::Node => fields.push(domains.nodes),
            IndexKind::Link => fields.push(domains.links),
            _ => {}
        }
        let Some(Ty::Struct(_, theta)) = &Self::ty(body, index) else {
            return outside("a domain index by an untyped handle");
        };
        let theta = theta.clone();
        let locate = if kind == IndexKind::Link {
            domains.link_slot_of
        } else {
            domains.slot_of
        };
        let locate = self.code_for(locate, theta)?;
        let unit = &self.modules[body.module.0 as usize - std_modules()];
        let span = body.ast.expr(base).span;
        let Some(written) = unit.source.get(span.start as usize..span.end as usize) else {
            return stuck("a domain index whose base lies outside its source");
        };
        let shown = match body.tables.expr_tys.get(&base) {
            Some(ty) => format!("{written}: {}", display(ty, self.world)),
            None => return outside("a domain index of an untyped base"),
        };
        let root = place.root;
        let part = |field: u32| {
            let path = fields
                .iter()
                .chain([&field])
                .map(|field| Proj::Field(*field))
                .collect();
            term(Term::Read(Rc::new(Place { root, path })))
        };
        let handle = self.operand(body, index)?;
        let site = self.site(body.module, body.ast.expr(id).span);
        let args = vec![
            Arg {
                param: 2,
                kind: ArgKind::Value(handle),
            },
            Arg {
                param: 0,
                kind: ArgKind::Value(part(domains.tag)),
            },
            Arg {
                param: 1,
                kind: ArgKind::Value(part(domains.marks)),
            },
            Arg {
                param: 3,
                kind: ArgKind::Value(term(Term::Value(Value::str(&shown)))),
            },
        ];
        let slot = term(Term::Call(Callee::Fn(locate), args, site));
        let mut path: Vec<Proj> = fields.into_iter().map(Proj::Field).collect();
        path.extend([
            Proj::Field(domains.values),
            Proj::Index(slot, site),
            Proj::Field(0),
        ]);
        Ok(Place { root, path })
    }

    fn string(&mut self, body: &mut Body<'checked>, parts: &[StrPart]) -> Done<T> {
        self.fire(Rule::ESugar);
        if let [StrPart::Text(text)] = parts {
            self.fire(Rule::GValue);
            return Ok(term(Term::Value(Value::str(text))));
        }
        if parts.is_empty() {
            return Ok(term(Term::Value(Value::str(""))));
        }
        let mut args = Vec::with_capacity(parts.len());
        for (index, part) in parts.iter().enumerate() {
            let piece = match part {
                StrPart::Text(text) => term(Term::Value(Value::str(text))),
                StrPart::Hole { expr, format, .. } => {
                    let format = match format {
                        Some(spec) => self.format(spec),
                        None => Format::default(),
                    };
                    let shown = self.operand(body, *expr)?;
                    let site = self.site(body.module, body.ast.expr(*expr).span);
                    term(Term::Primitive(
                        Prim::Show(format),
                        vec![Arg {
                            param: 0,
                            kind: ArgKind::Value(shown),
                        }],
                        site,
                    ))
                }
            };
            args.push(Arg {
                param: index as u32,
                kind: ArgKind::Value(piece),
            });
        }
        let site = Site(0);
        Ok(term(Term::Primitive(Prim::Concat, args, site)))
    }

    fn format(&mut self, spec: &wizir::expr::FormatSpec) -> Format {
        self.fire(Rule::ESugar);
        let kind = spec.kind.map(|kind| match kind {
            wizir::expr::FmtKind::HexLower => FormatKind::HexLower,
            wizir::expr::FmtKind::HexUpper => FormatKind::HexUpper,
            wizir::expr::FmtKind::Binary => FormatKind::Binary,
            wizir::expr::FmtKind::Scientific => FormatKind::Scientific,
            wizir::expr::FmtKind::Percent => FormatKind::Percent,
        });
        Format {
            align: spec.align.map(|align| match align {
                wizir::expr::Align::Left => Align::Left,
                wizir::expr::Align::Right => Align::Right,
                wizir::expr::Align::Center => Align::Center,
            }),
            plus: spec.plus,
            zero: spec.zero,
            width: spec.width,
            comma: spec.comma,
            precision: spec.precision,
            kind,
        }
    }

    fn binary(
        &mut self,
        body: &mut Body<'checked>,
        id: ExprId,
        op: wizir::expr::BinOp,
        lhs: ExprId,
        rhs: ExprId,
        site: Site,
    ) -> Done<T> {
        let left = self.operand(body, lhs)?;
        let right = self.operand(body, rhs)?;
        Ok(match op {
            wizir::expr::BinOp::And => {
                term(Term::If(left, right, term(Term::Value(Value::Bool(false)))))
            }
            wizir::expr::BinOp::Or => {
                term(Term::If(left, term(Term::Value(Value::Bool(true))), right))
            }
            wizir::expr::BinOp::OrElse => {
                let option = self.data_enum(self.world.option);
                let slot = body.fresh();
                let payload = Place {
                    root: Root::Local(slot),
                    path: Vec::new(),
                };
                let taken = self.read_or_move(body, id, payload);
                term(Term::Match(
                    left,
                    vec![
                        Arm {
                            pat: Pat::Ctor(option, 0, vec![Pat::temporary(slot)]),
                            guard: None,
                            body: taken,
                            site,
                            end: site,
                        },
                        Arm {
                            pat: Pat::Ctor(option, 1, Vec::new()),
                            guard: None,
                            body: right,
                            site,
                            end: site,
                        },
                    ],
                ))
            }
            op => term(Term::Binary(
                binop(op).expect("an ordinary operator"),
                left,
                right,
                site,
            )),
        })
    }

    /// An ordering chain: each operand once, left to right, none after a false comparison.
    fn chain(
        &mut self,
        body: &mut Body<'checked>,
        operands: &[ExprId],
        ops: &[wizir::expr::BinOp],
        site: Site,
    ) -> Done<T> {
        let mut slots = Vec::with_capacity(operands.len());
        let mut binds = Vec::with_capacity(operands.len());
        for operand in operands {
            let slot = body.fresh();
            let value = self.operand(body, *operand)?;
            let at = self.site(body.module, body.ast.expr(*operand).span);
            binds.push(Stmt::Bind(Pat::temporary(slot), value, at));
            slots.push(slot);
        }
        let read = |slot: u32| {
            term(Term::Read(Rc::new(Place {
                root: Root::Local(slot),
                path: Vec::new(),
            })))
        };
        let mut rest = term(Term::Value(Value::Bool(true)));
        for (index, op) in ops.iter().enumerate().rev() {
            let Some(op) = binop(*op) else {
                return outside("a chain of a short-circuit operator");
            };
            let test = term(Term::Binary(
                op,
                read(slots[index]),
                read(slots[index + 1]),
                site,
            ));
            let tested = term(Term::If(test, rest, term(Term::Value(Value::Bool(false)))));
            let bind = binds.pop().expect("one binding per operand");
            rest = term(Term::Block(vec![bind], tested, site));
        }
        let first = binds.pop().expect("a chain has two operands");
        Ok(term(Term::Block(vec![first], rest, site)))
    }

    fn block(&mut self, body: &mut Body<'checked>, block: &ast::Block, site: Site) -> Done<T> {
        let mut statements = Vec::with_capacity(block.statements.len());
        for statement in &block.statements {
            self.statement(body, statement, &mut statements)?;
        }
        let tail = match block.tail {
            Some(tail) => self.expr(body, tail)?,
            None => unit(),
        };
        Ok(term(Term::Block(statements, tail, site)))
    }

    fn statement(
        &mut self,
        body: &mut Body<'checked>,
        statement: &ast::Stmt,
        into: &mut Vec<Stmt>,
    ) -> Done<()> {
        self.fire(Rule::EStmt);
        let site = self.site(body.module, statement.span);
        match &statement.kind {
            StmtKind::RejectedFunction(_) => return outside("a local function"),
            StmtKind::Let { target, value, .. } => {
                if body.default {
                    return outside("a binding inside a default");
                }
                let value = self.operand(body, *value)?;
                let pat = self.pattern(body, *target)?;
                into.push(Stmt::Bind(pat, value, site));
            }
            StmtKind::Assign {
                target,
                op: None,
                value,
            } if matches!(&body.ast.expr(*target).kind, ExprKind::Tuple(items) if !items.is_empty()) =>
            {
                let value = self.operand(body, *value)?;
                let mut targets = Vec::new();
                let pattern = body.assignment_pattern(*target, &mut targets);
                let mut assigned = vec![Stmt::Bind(pattern, value, site)];
                for (item, slot) in targets {
                    let Some(place) = self.place(body, item)? else {
                        return outside("an assignment to something other than a place");
                    };
                    let local = Rc::new(Place {
                        root: Root::Local(slot),
                        path: Vec::new(),
                    });
                    let part = if self.copy(body, Self::written(body, item)) {
                        term(Term::Read(local))
                    } else {
                        term(Term::Move(local))
                    };
                    let at = self.site(body.module, body.ast.expr(item).span);
                    assigned.push(Stmt::Assign(Rc::new(place), None, part, at));
                }
                into.push(Stmt::Evaluate(
                    term(Term::Block(assigned, unit(), site)),
                    site,
                ));
            }
            StmtKind::Assign { target, op, value } => {
                let place = match &body.ast.expr(*target).kind {
                    ExprKind::Index { base, index }
                        if body.tables.index_kind.get(target) == Some(&IndexKind::ListSlice) =>
                    {
                        match self.place(body, *base)? {
                            Some(mut place) => {
                                let at = self.site(body.module, body.ast.expr(*target).span);
                                let range = self.operand(body, *index)?;
                                place.path.push(Proj::Index(range, at));
                                Some(place)
                            }
                            None => None,
                        }
                    }
                    _ => self.place(body, *target)?,
                };
                let Some(place) = place else {
                    return outside("an assignment to something other than a place");
                };
                let op = match op {
                    Some(op) => match binop(*op) {
                        Some(op) => Some(op),
                        None => return outside("a compound short-circuit"),
                    },
                    None => None,
                };
                let value = self.operand(body, *value)?;
                into.push(Stmt::Assign(Rc::new(place), op, value, site));
            }
            StmtKind::Expr(value) => {
                let value = self.expr(body, *value)?;
                into.push(Stmt::Evaluate(value, site));
            }
            StmtKind::Loop(kind) => {
                let looped = match kind {
                    ast::LoopKind::Iter {
                        pat,
                        iterable,
                        body: inner,
                    } => {
                        let mut entries = None;
                        match &Self::ty(body, *iterable) {
                            Some(
                                Ty::List(_) | Ty::Map(..) | Ty::Set(_) | Ty::Deque(_) | Ty::Bytes,
                            ) => {}
                            Some(Ty::Struct(id, _))
                                if *id == self.world.range || Some(*id) == self.world.stride() => {}
                            Some(Ty::Struct(id, theta))
                                if self
                                    .world
                                    .domains
                                    .is_some_and(|domains| domains.arena == *id) =>
                            {
                                let domains = self.world.domains.expect("an arena is a domain");
                                entries = Some(self.code_for(domains.entries, theta.clone())?);
                            }
                            _ => {
                                return outside(
                                    "an iteration of something other than a list or range",
                                );
                            }
                        }
                        let linear = !self.copy(body, Self::written(body, *iterable));
                        let mut iterable = self.operand(body, *iterable)?;
                        if let Some(entries) = entries {
                            let args = vec![Arg {
                                param: 0,
                                kind: ArgKind::Value(iterable),
                            }];
                            iterable = term(Term::Call(Callee::Fn(entries), args, site));
                        }
                        let pat = self.pattern(body, *pat)?;
                        let inner = self.expr(body, *inner)?;
                        Term::Loop(
                            Loop::Iterate {
                                pat,
                                iterable,
                                linear,
                            },
                            inner,
                            site,
                        )
                    }
                    ast::LoopKind::While {
                        condition,
                        body: inner,
                    } => {
                        let condition = self.operand(body, *condition)?;
                        Term::Loop(Loop::Pretest(condition), self.expr(body, *inner)?, site)
                    }
                    ast::LoopKind::Infinite { body: inner } => {
                        Term::Loop(Loop::Infinite, self.expr(body, *inner)?, site)
                    }
                };
                into.push(Stmt::Evaluate(term(looped), site));
            }
            StmtKind::Assert { condition, message } => {
                into.push(Stmt::Evaluate(
                    self.assertion(body, *condition, *message, site)?,
                    site,
                ));
            }
        }
        Ok(())
    }

    /// `assert c, m` is `if(c, (), panic(m))`; with no message a comparison shows both sides.
    fn assertion(
        &mut self,
        body: &mut Body<'checked>,
        condition: ExprId,
        message: Option<ExprId>,
        site: Site,
    ) -> Done<T> {
        if let Some(message) = message {
            let condition = self.operand(body, condition)?;
            let message = self.operand(body, message)?;
            return Ok(term(Term::If(condition, unit(), panic_with(message, site))));
        }
        if let ExprKind::Binary { op, lhs, rhs } = &body.ast.expr(condition).kind
            && op.is_comparison()
        {
            let op = binop(*op).expect("a comparison");
            let (left, right) = (body.fresh(), body.fresh());
            let read = |slot: u32| {
                term(Term::Read(Rc::new(Place {
                    root: Root::Local(slot),
                    path: Vec::new(),
                })))
            };
            let shown = |slot: u32| {
                term(Term::Primitive(
                    Prim::Show(Format::default()),
                    vec![Arg {
                        param: 0,
                        kind: ArgKind::Value(read(slot)),
                    }],
                    site,
                ))
            };
            let text = |text: String| term(Term::Value(Value::str(&text)));
            let message = term(Term::Primitive(
                Prim::Concat,
                [
                    text("assertion failed: ".to_string()),
                    shown(left),
                    text(format!(" {} ", op.spelling())),
                    shown(right),
                ]
                .into_iter()
                .enumerate()
                .map(|(param, piece)| Arg {
                    param: param as u32,
                    kind: ArgKind::Value(piece),
                })
                .collect(),
                site,
            ));
            let lhs = self.operand(body, *lhs)?;
            let rhs = self.operand(body, *rhs)?;
            let test = term(Term::Binary(op, read(left), read(right), site));
            return Ok(term(Term::Block(
                vec![
                    Stmt::Bind(Pat::temporary(left), lhs, site),
                    Stmt::Bind(Pat::temporary(right), rhs, site),
                ],
                term(Term::If(test, unit(), panic_with(message, site))),
                site,
            )));
        }
        let condition = self.operand(body, condition)?;
        Ok(term(Term::If(
            condition,
            unit(),
            panic_with(term(Term::Value(Value::str("assertion failed"))), site),
        )))
    }

    fn pattern(&mut self, body: &mut Body<'checked>, id: PatId) -> Done<Pat> {
        self.fire(Rule::EPattern);
        self.fire(Rule::GPattern);
        let pat = body.ast.pat(id);
        Ok(match &pat.kind {
            PatKind::Missing(_) => return outside("a missing pattern"),
            PatKind::Wildcard(_) => Pat::Wild,
            PatKind::Path { .. } => match body.tables.pattern_resolutions.get(&id) {
                Some(PatRes::Binding(slot)) => Pat::Bind {
                    slot: *slot,
                    position: pat.span.start,
                },
                Some(PatRes::Variant {
                    enumeration,
                    variant,
                    fields,
                }) => {
                    let arity = self.world.enum_info(*enumeration).variants[*variant as usize]
                        .1
                        .len();
                    let data = self.data_enum(*enumeration);
                    Pat::Ctor(data, *variant, self.fields(body, arity, fields)?)
                }
                Some(PatRes::Struct { id: owner, fields }) => {
                    let arity = self.world.struct_info(*owner).fields.len();
                    let ty = body
                        .tables
                        .pat_tys
                        .get(&id)
                        .map(|ty| body.instance.close(ty));
                    let data = self.struct_instance(*owner, ty.as_ref())?;
                    Pat::Ctor(data, 0, self.fields(body, arity, fields)?)
                }
                None => return outside("an unresolved pattern"),
            },
            PatKind::Tuple(items) => {
                let mut elaborated = Vec::with_capacity(items.len());
                for item in items {
                    elaborated.push(self.pattern(body, *item)?);
                }
                Pat::Tuple(elaborated)
            }
            PatKind::LitInt(value) => Pat::Literal(integer(body.tables.pat_tys.get(&id), *value)?),
            PatKind::LitBool(value) => Pat::Literal(Value::Bool(*value)),
            PatKind::LitStr(text) => Pat::Literal(Value::str(text)),
            PatKind::Range { lo, hi, inclusive } => {
                Pat::IntRange(integer_bits(*lo), integer_bits(*hi), *inclusive)
            }
            PatKind::Or(alternatives) => {
                let mut elaborated = Vec::with_capacity(alternatives.len());
                for alternative in alternatives {
                    elaborated.push(self.pattern(body, *alternative)?);
                }
                Pat::Or(elaborated)
            }
        })
    }

    /// Labels reorder into declaration order; a field the pattern does not name is a wildcard.
    fn fields(
        &mut self,
        body: &mut Body<'checked>,
        arity: usize,
        fields: &[(u32, PatId)],
    ) -> Done<Vec<Pat>> {
        let mut elaborated = vec![Pat::Wild; arity];
        for (index, pat) in fields {
            elaborated[*index as usize] = self.pattern(body, *pat)?;
        }
        Ok(elaborated)
    }

    /// A closure value; a task's thunk (`[R-SPAWN]`) moves its linear captures and copies the rest.
    fn closure_value(&mut self, body: &Body<'checked>, id: ExprId, thunk: bool) -> Done<T> {
        let Some(info) = body.tables.closures.get(&id) else {
            return outside("an unrecorded closure");
        };
        let slot_tys = body.tables.bodies.get(&body.key).map(|info| &info.slot_tys);
        let types: Vec<Option<Ty>> = info
            .captures
            .iter()
            .map(|source| match source {
                CaptureSource::Local(slot) => slot_tys
                    .and_then(|types| types.get(*slot as usize))
                    .cloned(),
                CaptureSource::Capture(index) => {
                    body.captures.get(*index as usize).cloned().flatten()
                }
            })
            .collect();
        let mut captures = Vec::with_capacity(info.captures.len());
        for (index, source) in info
            .captures
            .iter()
            .enumerate()
            .skip(body.instance.witnesses.len())
        {
            let moved = thunk
                && types[index]
                    .as_ref()
                    .is_some_and(|ty| self.linear(body, ty));
            captures.push(Capture {
                from: match source {
                    CaptureSource::Local(slot) => Root::Local(*slot),
                    CaptureSource::Capture(index) => body.capture(*index),
                },
                cell: info.capture_cells.contains(&(index as u32)),
                escaping: info.escaping,
                moved,
            });
        }
        let function = self.closure(body.module, id, body.instance.clone(), types, thunk)?;
        let code = self.reserve(InstanceKey::Local, function);
        Ok(term(Term::Closure(code, captures)))
    }

    /// `try e`: `match(e) { Ok(x) => x, Err(y) => return(Err(c(y))) }`, where `c(y)` is `y` when the
    /// function's error type is written as `y`'s, and otherwise the `convert` of the `ConvertsTo`
    /// conformance `[S-ENTAIL]` selects for the closed types, which is `[E-REQUIRE]` when `y`'s written
    /// type is a type parameter.
    fn try_term(&mut self, body: &mut Body<'checked>, id: ExprId, operand: ExprId) -> Done<T> {
        let result = self.world.result;
        let (written_from, written_to) = match (body.tables.expr_tys.get(&operand), &body.result) {
            (Some(Ty::Enum(found, args)), Ty::Enum(wanted, returned))
                if *found == result && *wanted == result =>
            {
                match (args.get(1), returned.get(1)) {
                    (Some(from), Some(to)) => (from, to),
                    _ => return outside("try of a Result with no error type"),
                }
            }
            _ => return outside("try of something other than a Result"),
        };
        let from = body.instance.close(written_from);
        let convert = if written_from == written_to {
            None
        } else {
            if matches!(written_from, Ty::Param(_)) {
                self.fire(Rule::ERequire);
            }
            let to = body.instance.close(written_to);
            Some(self.conversion(&from, &to)?)
        };
        let data = self.data_enum(result);
        let scrutinee = self.operand(body, operand)?;
        let (ok, err) = (body.fresh(), body.fresh());
        let local = |slot: u32| Place {
            root: Root::Local(slot),
            path: Vec::new(),
        };
        let value = self.read_or_move(body, id, local(ok));
        let error = if self.copy(body, Some(written_from)) {
            term(Term::Read(Rc::new(local(err))))
        } else {
            term(Term::Move(Rc::new(local(err))))
        };
        let site = self.site(body.module, body.ast.expr(id).span);
        let error = match convert {
            None => error,
            Some(code) => term(Term::Call(
                Callee::Fn(code),
                vec![Arg {
                    param: 0,
                    kind: ArgKind::Value(error),
                }],
                site,
            )),
        };
        Ok(term(Term::Match(
            scrutinee,
            vec![
                Arm {
                    pat: Pat::Ctor(data, 0, vec![Pat::temporary(ok)]),
                    guard: None,
                    body: value,
                    site,
                    end: site,
                },
                Arm {
                    pat: Pat::Ctor(data, 1, vec![Pat::temporary(err)]),
                    guard: None,
                    body: term(Term::Return(
                        term(Term::Ctor(data, 1, vec![(0, error)])),
                        site,
                    )),
                    site,
                    end: site,
                },
            ],
        )))
    }

    /// A resolved call: written order, each argument by its parameter's mode (`[E-PLACE]`, `[R-CALL]`).
    fn call(
        &mut self,
        body: &mut Body<'checked>,
        id: ExprId,
        receiver: Option<ExprId>,
        callee: Option<ExprId>,
        args: &[ast::Arg],
    ) -> Done<T> {
        let Some(resolution) = body.tables.call_resolutions.get(&id) else {
            return outside("an unresolved call");
        };
        let resolution: &CallRes = resolution;
        let site = self.site(body.module, body.ast.expr(id).span);
        if args.iter().any(|arg| arg.label.is_some()) {
            self.fire(Rule::ESugar);
        }
        let modes: Vec<Mode> = match &resolution.target {
            CallTarget::Fn(function) => modes(&self.world.fn_info(*function).params),
            CallTarget::Requirement {
                interface,
                requirement,
                ..
            } => modes(
                &self.world.interface_info(*interface).requirements[*requirement as usize].params,
            ),
            CallTarget::Builtin(builtin) => {
                let signature = self.world.builtin(*builtin);
                (0..signature.params.len())
                    .map(|param| match param {
                        0 if signature.written.first_inout => Mode::Inout,
                        0 if signature.written.first_read => Mode::Read,
                        _ => Mode::Value,
                    })
                    .collect()
            }
            _ => vec![Mode::Value; resolution.args.len()],
        };
        let defaults = match &resolution.target {
            CallTarget::Fn(function)
                if resolution
                    .args
                    .iter()
                    .any(|source| matches!(source, ArgSource::Default(_))) =>
            {
                let info = self.world.fn_info(*function);
                let mut instance = body.instance.clone();
                instance.defaults.push(Self::written_args(body, id));
                instance.witnesses = &info.witnesses;
                (info.module, instance)
            }
            CallTarget::StructCtor(owner) | CallTarget::StructUpdate(owner) => {
                let theta = match &Self::ty(body, id) {
                    Some(Ty::Struct(_, args)) => args.as_slice().into(),
                    _ => Rc::from([]),
                };
                let instance = Instance {
                    theta,
                    defaults: Vec::new(),
                    witnesses: &[],
                };
                (self.world.struct_info(*owner).module, instance)
            }
            _ => (body.module, body.instance.clone()),
        };
        let mut ordered: Vec<(usize, u32, ArgSource)> = resolution
            .args
            .iter()
            .enumerate()
            .map(|(param, source)| {
                let order = match source {
                    ArgSource::Receiver => 0,
                    ArgSource::Given(index) => 1 + *index as usize,
                    ArgSource::Default(_) => 1 + args.len() + param,
                };
                (order, param as u32, *source)
            })
            .collect();
        ordered.sort_by_key(|(order, ..)| *order);
        match &resolution.target {
            CallTarget::StructCtor(owner) => {
                let data = self.struct_instance(*owner, Self::ty(body, id).as_ref())?;
                let fields = self.values(body, &ordered, receiver, args, &defaults)?;
                return Ok(term(Term::Ctor(data, 0, fields)));
            }
            CallTarget::Variant(enumeration, variant) => {
                let data = self.data_enum(*enumeration);
                let fields = self.values(body, &ordered, receiver, args, &defaults)?;
                return Ok(term(Term::Ctor(data, *variant, fields)));
            }
            CallTarget::StructUpdate(owner) => {
                return self.update(body, id, *owner, &resolution.args, args, site);
            }
            CallTarget::Fn(_)
            | CallTarget::Builtin(_)
            | CallTarget::Requirement { .. }
            | CallTarget::Value => {}
        }
        let mut elaborated = Vec::with_capacity(ordered.len());
        for (_, param, source) in &ordered {
            let mode = modes.get(*param as usize).copied().unwrap_or(Mode::Value);
            let expr = match source {
                ArgSource::Receiver => receiver.expect("a receiver argument has a receiver"),
                ArgSource::Given(index) => args[*index as usize].value,
                ArgSource::Default(default) => {
                    self.fire(Rule::ESugar);
                    let value = self.default(body, &defaults, *default)?;
                    let value = term(Term::Inline(value, site));
                    elaborated.push(Arg {
                        param: *param,
                        kind: match mode {
                            Mode::Read => ArgKind::OwnedRead(value),
                            Mode::Value | Mode::Inout => ArgKind::Value(value),
                        },
                    });
                    continue;
                }
            };
            let kind = match mode {
                Mode::Value => ArgKind::Value(self.operand(body, expr)?),
                Mode::Read => {
                    let linear = !self.copy(body, Self::written(body, expr));
                    match (linear, Self::field_path(body, expr)) {
                        (true, true) => {
                            let place = self.place(body, expr)?.expect("a field path is a place");
                            self.fire(Rule::EPlace);
                            ArgKind::Loan(Rc::new(place))
                        }
                        _ => ArgKind::OwnedRead(self.operand(body, expr)?),
                    }
                }
                Mode::Inout => {
                    let Some(place) = self.place(body, expr)? else {
                        return outside("an inout argument that is no place");
                    };
                    self.fire(Rule::EPlace);
                    let ty = resolution
                        .inout_sources
                        .iter()
                        .find(|source| source.param == *param)
                        .map(|source| &source.ty)
                        .or_else(|| Self::written(body, expr));
                    let copy = self.copy(body, ty);
                    ArgKind::Inout(Rc::new(place), copy)
                }
            };
            elaborated.push(Arg {
                param: *param,
                kind,
            });
        }
        Ok(match &resolution.target {
            CallTarget::Fn(function) if Some(*function) == self.world.range_reversal => {
                let (
                    Some(stride),
                    [
                        Arg {
                            kind: ArgKind::Value(window),
                            ..
                        },
                    ],
                ) = (self.world.stride(), elaborated.as_slice())
                else {
                    return outside("a reversal of no one range");
                };
                let stride = self.data_struct(stride)?;
                term(Term::Ctor(stride, 0, vec![(0, Rc::clone(window))]))
            }
            CallTarget::Fn(function) => {
                let args = Self::written_args(body, id);
                let code = if self.recursive(*function)
                    && args
                        .iter()
                        .any(|ty| exceeds_instance(ty, body.instance.layers()))
                {
                    self.erased_for(*function)
                } else {
                    self.code_for(
                        *function,
                        args.iter().map(|ty| body.instance.close(ty)).collect(),
                    )?
                };
                term(Term::Call(Callee::Fn(code), elaborated, site))
            }
            CallTarget::Requirement {
                interface,
                requirement,
                bound,
            } => {
                let (function, theta) = self.requirement(body, *interface, *requirement, *bound)?;
                let code = self.code_for(function, theta)?;
                term(Term::Call(Callee::Fn(code), elaborated, site))
            }
            CallTarget::Builtin(builtin) => {
                let kind = self.world.builtin(*builtin).written.kind;
                let prim = match kind {
                    Builtin::ComponentInstantiate => {
                        Prim::Component(body.module.0, foreign::ComponentOp::Instantiate)
                    }
                    Builtin::ComponentCall => {
                        Prim::Component(body.module.0, foreign::ComponentOp::Call)
                    }
                    Builtin::ComponentClose => {
                        Prim::Component(body.module.0, foreign::ComponentOp::Close)
                    }
                    Builtin::NativeTwin => Prim::NativeTwin(body.module.0),
                    Builtin::NativeCall => Prim::NativeCall,
                    Builtin::Cap(CapOp::Delegate) => Prim::Delegate(self.data_struct(DELEGATED)?),
                    _ => primitive(kind)?,
                };
                term(Term::Primitive(prim, elaborated, site))
            }
            _ => {
                let callee = match (callee, receiver) {
                    (Some(callee), _) => self.operand(body, callee)?,
                    (None, Some(base)) => {
                        let Some(field) = body.tables.field_resolutions.get(&id).copied() else {
                            return outside("a call of an unresolved field");
                        };
                        match self.place(body, base)? {
                            Some(mut place) => {
                                place.path.push(Proj::Field(field));
                                term(Term::Read(Rc::new(place)))
                            }
                            None => {
                                return self.held(body, base, site, |_, _, mut place| {
                                    place.path.push(Proj::Field(field));
                                    let callee = term(Term::Read(Rc::new(place)));
                                    Ok(term(Term::Call(Callee::Value(callee), elaborated, site)))
                                });
                            }
                        }
                    }
                    (None, None) => return outside("a value call with no callee"),
                };
                term(Term::Call(Callee::Value(callee), elaborated, site))
            }
        })
    }

    /// Whether an expression is a binding or a field path through one, which a `read` parameter borrows.
    fn field_path(body: &Body<'checked>, id: ExprId) -> bool {
        if body.bound.contains_key(&id) {
            return true;
        }
        match &body.ast.expr(id).kind {
            ExprKind::Name(_) => matches!(
                body.tables.name_resolutions.get(&id),
                Some(NameRes::Local(_) | NameRes::Capture(_))
            ),
            ExprKind::Field {
                base,
                optional: false,
                ..
            } if !body.tables.name_resolutions.contains_key(&id) => Self::field_path(body, *base),
            _ => false,
        }
    }

    fn values(
        &mut self,
        body: &mut Body<'checked>,
        ordered: &[(usize, u32, ArgSource)],
        receiver: Option<ExprId>,
        args: &[ast::Arg],
        defaults: &(ModuleId, Instance<'checked>),
    ) -> Done<Vec<(u32, T)>> {
        let mut fields = Vec::with_capacity(ordered.len());
        for (_, field, source) in ordered {
            let value = match source {
                ArgSource::Receiver => {
                    self.operand(body, receiver.expect("a receiver argument has a receiver"))?
                }
                ArgSource::Given(index) => self.operand(body, args[*index as usize].value)?,
                ArgSource::Default(default) => self.default(body, defaults, *default)?,
            };
            fields.push((*field, value));
        }
        Ok(fields)
    }

    /// A default argument, elaborated in its callee's module and instance.
    fn default(
        &mut self,
        body: &mut Body<'checked>,
        (module, instance): &(ModuleId, Instance<'checked>),
        expr: ExprId,
    ) -> Done<T> {
        if instance.theta.iter().any(has_param) {
            return outside("a default whose type argument remains open");
        }
        let module = *module;
        let mut scope = Body {
            module,
            key: body.key,
            ast: self.ast(module),
            tables: self.checked.tables(module),
            instance: instance.clone(),
            next_slot: body.next_slot,
            result: Ty::Error,
            constants: Vec::new(),
            default: true,
            captures: Vec::new(),
            moved: HashMap::new(),
            bound: HashMap::new(),
        };
        let value = self.expr(&mut scope, expr)?;
        body.next_slot = scope.next_slot;
        body.constants.extend(scope.constants);
        Ok(value)
    }

    /// `T(..b, f: e)`: bind the base, then each replacement, then build in field order.
    fn update(
        &mut self,
        body: &mut Body<'checked>,
        id: ExprId,
        owner: StructId,
        sources: &[ArgSource],
        args: &[ast::Arg],
        site: Site,
    ) -> Done<T> {
        let info = self.world.struct_info(owner);
        if info.resource {
            return outside("an update of a resource");
        }
        let type_args = match Self::written(body, id) {
            Some(Ty::Struct(_, type_args)) => type_args.clone(),
            _ => Vec::new(),
        };
        let data = self.data_struct(owner)?;
        let Some(base) = args.iter().find(|arg| arg.base) else {
            return outside("an update with no base");
        };
        let base_slot = body.fresh();
        let mut statements = vec![Stmt::Bind(
            Pat::temporary(base_slot),
            self.operand(body, base.value)?,
            site,
        )];
        let mut replaced: Vec<(u32, u32)> = Vec::new();
        let mut given: Vec<(u32, u32)> = sources
            .iter()
            .enumerate()
            .filter_map(|(field, source)| match source {
                ArgSource::Given(index) if *index != 0 => Some((*index, field as u32)),
                _ => None,
            })
            .collect();
        given.sort_unstable();
        for (index, field) in given {
            let slot = body.fresh();
            let value = self.operand(body, args[index as usize].value)?;
            statements.push(Stmt::Bind(Pat::temporary(slot), value, site));
            replaced.push((field, slot));
        }
        let mut fields = Vec::with_capacity(info.fields.len());
        for (field, (_, ty)) in info.fields.iter().enumerate() {
            let field = field as u32;
            let (place, ty) = match replaced.iter().find(|(at, _)| *at == field) {
                Some((_, slot)) => (
                    Place {
                        root: Root::Local(*slot),
                        path: Vec::new(),
                    },
                    substitute(ty, &type_args),
                ),
                None => (
                    Place {
                        root: Root::Local(base_slot),
                        path: vec![Proj::Field(field)],
                    },
                    substitute(ty, &type_args),
                ),
            };
            let taken = if self.copy(body, Some(&ty)) {
                term(Term::Read(Rc::new(place)))
            } else {
                term(Term::Move(Rc::new(place)))
            };
            fields.push((field, taken));
        }
        Ok(term(Term::Block(
            statements,
            term(Term::Ctor(data, 0, fields)),
            site,
        )))
    }
}
