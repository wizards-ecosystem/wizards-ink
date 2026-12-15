mod arithmetic;
mod body;
mod builtins;
mod bytes;
mod calls;
mod cells;
mod channels;
mod closures;
mod compare;
mod constant;
mod conversion;
mod dictionaries;
mod entry;
mod erasure;
mod format;
mod host;
mod indirect;
pub mod layouts;
mod math;
pub mod metadata;
mod mutate;
mod numeric;
mod places;
mod queues;
mod references;
mod sequences;
mod signatures;
mod slice;
mod standalone;
mod static_data;
mod tables;
mod tasks;
mod text;
pub use standalone::object;
mod typing;
mod unwind;
mod vacancy;
mod values;
mod writebacks;

use std::collections::BTreeMap;
use std::mem::{self, ManuallyDrop};

use cranelift::module::{DataDescription, DataId, FuncId, Linkage, Module};
use cranelift::prelude::FunctionBuilderContext;
use wizexec::authority::Launch;
use wizexec::compiled::abi::{self, LayoutId, SiteId};
use wizexec::compiled::failure::Failure;
use wizexec::compiled::start;
use wizexec::execution::{ConfigurationError, ExecutionProfile};
use wizexec::runtime::RuntimeDriver;
use wizir::code::{BodyId, Program, Shape, TypeId};
use wizir::ids::Close;

use super::JitCode;
use builtins::Runtime;
pub(crate) use builtins::register;
use layouts::{Form, Layouts};
use metadata::Metadata;
use typing::Typing;

use abi::Entry;

pub struct Executable {
    entry: Entry,
    launch: Launch,
    declarations: wizir::image::Declarations,
    frame: usize,
    constants: usize,
    metadata: Metadata,
    sites: Vec<(BodyId, u32)>,
    _code: JitCode,
}

impl std::fmt::Debug for Executable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Executable")
            .field("sites", &self.sites.len())
            .field("layouts", &self.metadata.table().layouts.len())
            .finish_non_exhaustive()
    }
}

impl Executable {
    pub fn site(&self, id: SiteId) -> (BodyId, u32) {
        self.sites[id.0 as usize]
    }

    pub fn run(
        &self,
        profile: ExecutionProfile,
        limit: u64,
        driver: &mut dyn RuntimeDriver,
    ) -> Result<Result<(), Failure>, ConfigurationError> {
        self.run_with(profile, limit, driver, None)
    }

    pub fn run_with(
        &self,
        profile: ExecutionProfile,
        limit: u64,
        driver: &mut dyn RuntimeDriver,
        components: Option<wizexec::compiled::foreign::Support>,
    ) -> Result<Result<(), Failure>, ConfigurationError> {
        // SAFETY: The verified module owns this entry, all closers and the data
        // describing its objects for the full duration of the call.
        unsafe {
            start::run(
                start::Image {
                    entry: self.entry,
                    table: self.metadata.table(),
                    frame: self.frame,
                    constants: self.constants,
                    launch: &self.launch,
                    declarations: &self.declarations,
                    components,
                },
                profile,
                limit,
                driver,
            )
        }
    }
}

pub fn load(program: &Program, launch: &Launch, optimized: bool) -> Result<Executable, String> {
    let mut module = JitCode(ManuallyDrop::new(super::jit_module(optimized)?));
    let code = lower(program, launch, &mut *module)?;
    module
        .finalize_definitions()
        .map_err(|error| error.to_string())?;
    // SAFETY: The entry and closer signatures are checked before taking any code address.
    // All of the addresses stay private to the owner of the finalized module.
    let entry =
        unsafe { mem::transmute::<*const u8, Entry>(module.get_finalized_function(code.entry)) };
    let mut metadata = Metadata::new(&code.layouts, &program.world, |target| {
        let address = module.get_finalized_function(code.closers[&target]);
        // SAFETY: This body takes only the concrete resource object and returns status.
        Ok(unsafe { mem::transmute::<*const u8, abi::Close>(address) })
    })?;
    metadata.link_callbacks(|ty| {
        let address = module.get_finalized_function(code.callbacks[&ty]);
        // SAFETY: Each adapter receives this signature's closure and packed argument slots.
        unsafe { mem::transmute::<*const u8, abi::CallbackEntry>(address) }
    });
    let sites = standalone::locations(program, &code.sites, &mut metadata)?;
    metadata.sites = sites;
    Ok(Executable {
        launch: launch.clone(),
        declarations: if program.bindings.is_empty() && program.components.is_empty() {
            wizir::image::Declarations::default()
        } else {
            wizir::image::Declarations {
                modules: program.world.modules.clone(),
                components: program.components.clone(),
                bindings: program.bindings.clone(),
            }
        },
        entry,
        frame: code.frame,
        constants: program.consts.len(),
        metadata,
        sites: code.sites,
        _code: module,
    })
}

fn close_body(program: &Program, target: Close) -> Result<BodyId, String> {
    let Close::Fn(id) = target else {
        return Err("native host resource closer is unavailable".to_owned());
    };
    let id = program.fns[id.0 as usize];
    let body = program.body(id);
    if body.params.len() != 1
        || body.site.is_some()
        || body.params[0].mode != wizir::code::ParamMode::ByValue
        || !matches!(program.types.get(body.result), Some(Shape::Unit))
        || !matches!(
            body.entry[0].id().and_then(|id| program.types.get(id)),
            Some(Shape::Struct(..))
        )
    {
        return Err(format!("invalid native closer {}", body.name));
    }
    Ok(id)
}

#[derive(Clone, Copy)]
struct Instance {
    body: BodyId,
    receiver: Option<TypeId>,
    function: FuncId,
}

struct Code {
    layouts: Layouts,
    closers: BTreeMap<TypeId, FuncId>,
    callbacks: BTreeMap<TypeId, FuncId>,
    sites: Vec<(BodyId, u32)>,
    entry: FuncId,
    frame: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Static {
    String(u32),
    Buffer,
    Variant(u32),
    Function(FuncId),
}

struct Compiler<'module, M> {
    program: &'module Program,
    module: &'module mut M,
    runtime: Runtime<FuncId>,
    layouts: Layouts,
    functions: BTreeMap<BodyId, FuncId>,
    pending: Vec<Instance>,
    statics: BTreeMap<(u32, Static), DataId>,
    references: BTreeMap<(references::Reference, u32), (LayoutId, FuncId)>,
    dispatch: BTreeMap<(u32, Vec<TypeId>, TypeId), DataId>,
    task_entries: BTreeMap<TypeId, FuncId>,
    callbacks: BTreeMap<TypeId, FuncId>,
    channels: bool,
    tasks: bool,
    adapter_frame: usize,
}

fn validate_launch(program: &Program, launch: &Launch) -> Result<(), String> {
    let root = launch.root();
    let required = Launch::unflagged_for(program);
    if root == required.root() {
        return Ok(());
    }
    let mut grants = root
        .bounds()
        .iter()
        .map(|b| format!("{}:{}", b.effect, b.target))
        .collect::<Vec<_>>();
    grants.extend(
        root.effects()
            .iter()
            .filter(|effect| !root.bounds().iter().any(|b| &b.effect == *effect))
            .cloned(),
    );
    let allowance = wizexec::authority::Allowance::parse(&grants, true)
        .map_err(|error| format!("invalid launch grants: {error}"))?;
    if Launch::derive(program, &allowance).is_ok_and(|derived| derived.root() == root) {
        Ok(())
    } else {
        Err("launch grants do not match the verified entry".to_owned())
    }
}

fn lower(program: &Program, launch: &Launch, module: &mut impl Module) -> Result<Code, String> {
    let (_, types) = wizir::verify::verify(program).map_err(|error| error.to_string())?;
    let main = program.main.ok_or("native program needs a main function")?;
    let id = program.fns[main.function.0 as usize];
    validate_launch(program, launch)?;
    let analysis = program.context();
    analysis.types.replace(types.clone());
    let runtime = Runtime::declare(module)?;
    let mut compiler = Compiler {
        program,
        module,
        runtime,
        tasks: program.bodies.iter().any(|body| {
            body.code.iter().any(|op| {
                matches!(
                    op,
                    wizir::code::Op::Spawn(..) | wizir::code::Op::Supervise(..)
                )
            })
        }),
        channels: types
            .shapes()
            .iter()
            .any(|shape| matches!(shape, Shape::Chan(_))),
        layouts: Layouts::new(types),
        functions: BTreeMap::new(),
        pending: Vec::new(),
        statics: BTreeMap::new(),
        references: BTreeMap::new(),
        dispatch: BTreeMap::new(),
        task_entries: BTreeMap::new(),
        callbacks: BTreeMap::new(),
        adapter_frame: 0,
    };
    let target = compiler.declare(id)?;
    let entry = entry::define(&mut compiler, id, target)?;
    let mut builder = FunctionBuilderContext::new();
    let mut sites = Vec::new();
    let mut checked = 0;
    let mut frame = 0;
    let mut closers = BTreeMap::new();
    while let Some(instance) = compiler.pending.pop() {
        let id = instance.body;
        let body = program.body(id);
        let mut typing = Typing::new(&analysis, body)?;
        if let Some(receiver) = instance.receiver {
            if !body.cells.is_empty()
                || body
                    .code
                    .iter()
                    .any(|op| matches!(op, wizir::code::Op::Closure(..)))
            {
                return Err(
                    "specialized resource closer requires a bound closure environment".to_owned(),
                );
            }
            compiler.layouts.specialize(
                &mut typing,
                body.entry[0].id().ok_or("missing resource receiver")?,
                receiver,
            )?;
        }
        let start = u32::try_from(sites.len()).map_err(|_| "too many native sites")?;
        let length = u32::try_from(body.code.len()).map_err(|_| "native body exceeds u32")?;
        start.checked_add(length).ok_or("too many native sites")?;
        sites.extend((0..length).map(|pc| (id, pc)));
        let bytes = body::emit(&mut compiler, &mut builder, instance, &typing, start)
            .map_err(|error| format!("native body {}: {error}", body.name))?;
        frame = frame.max(bytes);
        while checked < compiler.layouts.entries().len() {
            if let Form::Struct { declaration } = compiler.layouts.entries()[checked].form
                && let Some(target) = program.world.structs[declaration.0 as usize].close
            {
                let close = close_body(program, target)?;
                let ty = compiler.layouts.entries()[checked].ty;
                let function = if program.body(close).entry[0].id() == Some(ty) {
                    compiler.declare(close)?
                } else {
                    compiler.define_instance(close, Some(ty))?
                };
                closers.insert(ty, function);
            }
            checked += 1;
        }
    }
    Ok(Code {
        frame: frame
            .checked_add(compiler.adapter_frame)
            .ok_or("native adapter and body frame sizes overflow")?,
        layouts: compiler.layouts,
        callbacks: compiler.callbacks,
        closers,
        entry,
        sites,
    })
}

impl<M: Module> Compiler<'_, M> {
    fn declare(&mut self, id: BodyId) -> Result<FuncId, String> {
        if let Some(&func) = self.functions.get(&id) {
            return Ok(func);
        }
        let func = self.define_instance(id, None)?;
        self.functions.insert(id, func);
        Ok(func)
    }

    fn define_instance(&mut self, id: BodyId, receiver: Option<TypeId>) -> Result<FuncId, String> {
        let body = self.program.body(id);
        let signature = signatures::signature(
            self.module,
            &mut self.layouts,
            &self.program.world,
            body,
            receiver,
        )?;
        let name = match receiver {
            Some(ty) => format!("wizzy_close_{}_{}", id.0, ty.0),
            None => format!("wizzy_body_{}", id.0),
        };
        let function = self
            .module
            .declare_function(&name, Linkage::Local, &signature)
            .map_err(|error| error.to_string())?;
        self.pending.push(Instance {
            body: id,
            receiver,
            function,
        });
        Ok(function)
    }

    fn layout(&mut self, ty: TypeId) -> Result<LayoutId, String> {
        self.layouts.define(&self.program.world, ty)
    }

    fn data(&mut self, layout: LayoutId, value: Static) -> Result<DataId, String> {
        let key = (layout.0, value);
        if let Some(&data) = self.statics.get(&key) {
            return Ok(data);
        }
        let tag = match value {
            Static::Variant(tag) => tag,
            _ => 0,
        };
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&abi::STATIC_COUNT.to_le_bytes());
        bytes.extend_from_slice(&layout.0.to_le_bytes());
        bytes.extend_from_slice(&tag.to_le_bytes());
        match value {
            Static::String(index) => {
                let string = &self.program.strings[index as usize];
                bytes.extend_from_slice(&(string.len() as u64).to_le_bytes());
                bytes.extend_from_slice(string.as_bytes());
            }
            Static::Buffer => bytes.resize(size_of::<abi::Buffer>(), 0),
            Static::Function(_) => bytes.resize(size_of::<abi::Closure>(), 0),
            Static::Variant(_) => {}
        }
        let mut description = DataDescription::new();
        description.define(bytes.into_boxed_slice());
        description.set_align(8);
        if let Static::Function(function) = value {
            let code = self.module.declare_func_in_data(function, &mut description);
            description.write_function_addr(abi::CLOSURE_CODE as u32, code);
        }
        let data = self
            .module
            .declare_anonymous_data(true, false)
            .map_err(|e| e.to_string())?;
        self.module
            .define_data(data, &description)
            .map_err(|e| e.to_string())?;
        self.statics.insert(key, data);
        Ok(data)
    }
}
