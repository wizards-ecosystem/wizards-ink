//! Shared C ABI dispatch for calls from verified WIR-M.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;
use std::thread::{self, ThreadId};

use wizir::builtin::Builtin;
use wizir::code::{BindingSite, Program};
use wizir::foreign::binding::{Affinity, Binding, Callback, Cross, Function, Returns};
use wizir::ids::ModuleId;
use wizir::numeric::{FixedInt, RawFloat};
use wizir::span::Span;

use crate::authority::Launch;
use crate::foreign::foreign_outcome;
use crate::interp::Panic;
use crate::interp::builtins::{BuiltinFailure, BuiltinSuccess, Outcome};
use crate::interp::value::Value;
use crate::runtime::observations::{Boundary, Kind};
use crate::runtime::{NativeAnswer, RuntimeDriver};

use super::call::{
    Prepared, callback_abort, callback_classes, callback_reach, callback_values, callback_word,
    prepare,
};
use super::callbacks::{new_owner, take_misuse, thunk, with_context};
use super::libraries::{Linked, Refusal, link};
use super::shapes::{Arg, Value as Word};

type Raised<T> = Result<T, Box<Panic>>;

const TWIN_NONE: &str = "native-twin-none";

/// The generated wrapper's instruction that crosses the native boundary.
#[derive(Clone, Copy, Debug)]
pub struct Site {
    pub module: ModuleId,
    pub span: Span,
}

/// The execution engine's side of a native boundary on the current task.
pub trait Host {
    fn bindings(&self) -> &[BindingSite];
    fn natives(&self) -> &Natives;
    fn natives_mut(&mut self) -> &mut Natives;
    fn driver(&mut self) -> &mut dyn RuntimeDriver;
    fn observe_foreign(&mut self, kind: Kind, site: Site);
    /// Runs a callback to completion on the current task without a scheduler turn.
    fn invoke_callback(
        &mut self,
        callable: Value,
        args: Vec<Value>,
        site: Site,
    ) -> Result<Value, Box<Panic>>;
    fn raise(&self, site: Site, message: String) -> Box<Panic>;
}

/// The launch's linked bindings, loader thread and callback context identity.
#[derive(Debug, Default)]
pub struct Natives {
    linked: BTreeMap<(u32, u32), Linked>,
    loader: Option<ThreadId>,
    owner: u64,
    running: bool,
}

impl Natives {
    /// Opens only the bindings of an authorized launch, each checked against its lock first.
    /// Simulation opens none. Loader affinity binds to this thread.
    pub fn link(
        &mut self,
        program: &Program,
        launch: &Launch,
        driver: &dyn RuntimeDriver,
    ) -> Result<(), Refusal> {
        self.link_bindings(&program.bindings, launch, driver)
    }

    pub fn link_bindings(
        &mut self,
        bindings: &[BindingSite],
        launch: &Launch,
        driver: &dyn RuntimeDriver,
    ) -> Result<(), Refusal> {
        *self = Self {
            loader: Some(thread::current().id()),
            owner: new_owner(),
            ..Self::default()
        };
        if !driver.loads_native() {
            return Ok(());
        }
        self.linked = bindings
            .iter()
            .filter(|site| launch.opens(site.module.0, site.item))
            .map(|site| {
                link(launch.components(), &site.binding)
                    .map(|linked| ((site.module.0, site.item), linked))
            })
            .collect::<Result<_, _>>()?;
        Ok(())
    }
}

/// Runs one native primitive using the wrapper and the launch's binding contracts.
pub fn dispatch(host: &mut impl Host, kind: Builtin, args: &[Value], site: Site) -> Outcome {
    let mut dispatch = Dispatch { host };
    let result = match args {
        [Value::Tuple(fields)] => {
            let fields = fields.to_vec();
            match kind {
                Builtin::NativeTwin => dispatch.native_twin(&fields, site),
                _ => dispatch.native_call(&fields, site),
            }
        }
        _ => Err(dispatch.native_violation(site, "a primitive takes its operands as one value")),
    };
    match result {
        Ok(value) => Ok(BuiltinSuccess {
            value,
            writeback: None,
            owned: Vec::new(),
        }),
        Err(panic) => Err(BuiltinFailure {
            panic,
            owned: Vec::new(),
        }),
    }
}

struct Dispatch<'host> {
    host: &'host mut dyn Host,
}

impl Dispatch<'_> {
    fn binding_site(&self, fields: &[Value], site: Site) -> Raised<(Arc<Binding>, usize, u32)> {
        let item = operand(fields, 0).and_then(|item| u32::try_from(item).ok());
        let member = operand(fields, 1).and_then(|member| usize::try_from(member).ok());
        let found = item.zip(member).and_then(|(item, member)| {
            self.host
                .bindings()
                .iter()
                .find(|candidate| candidate.module == site.module && candidate.item == item)
                .map(|candidate| (Arc::clone(&candidate.binding), member, item))
        });
        found.ok_or_else(|| {
            self.native_violation(site, "this is not the call of a binding declaration")
        })
    }

    /// Asks the driver who answers; a twin's answer is held to the same arguments and the same nesting as the library's.
    fn native_twin(&mut self, fields: &[Value], site: Site) -> Raised<Value> {
        let (binding, member, _) = self.binding_site(fields, site)?;
        let call = call_name(&binding, member);
        match self.host.driver()
            .native(&call, binding.class, &|| digest(&fields[2..]))
        {
            Ok(NativeAnswer::Library) => Ok(Value::Bool(false)),
            Ok(NativeAnswer::Twin) if binding.twin.is_some() => {
                self.host.observe_foreign(
                    Kind::ForeignBegin { boundary: Boundary::Native },
                    site,
                );
                let checked = self
                    .contract_function(&binding, member, site)
                    .and_then(|function| {
                        prepare(&function, &fields[2..])
                            .map(drop)
                            .map_err(|message| self.native_violation(site, &message))?;
                        self.refuse_nested(&call, site)
                    });
                self.host.observe_foreign(
                    Kind::ForeignEnd {
                        boundary: Boundary::Native,
                        outcome: foreign_outcome(&checked),
                    },
                    site,
                );
                checked.map(|()| Value::Bool(true))
            }
            Ok(NativeAnswer::Twin) => Err(self.host.raise(
                site,
                format!(
                    "error[{TWIN_NONE}]: binding `{}` declares `twin none`, and a simulated run never loads native code",
                    binding.name
                ),
            )),
            Err(error) => Err(self.host.raise(
                site,
                format!("native call `{call}` failed: {error}"),
            )),
        }
    }

    fn refuse_nested(&self, call: &str, site: Site) -> Raised<()> {
        if self.host.natives().running {
            return Err(self.native_violation(
                site,
                &format!("reentrancy none: `{call}` was called from inside a callback of another binding call"),
            ));
        }
        Ok(())
    }

    fn native_call(&mut self, fields: &[Value], site: Site) -> Raised<Value> {
        self.host.observe_foreign(
            Kind::ForeignBegin {
                boundary: Boundary::Native,
            },
            site,
        );
        let result = self.call_library(fields, site);
        self.host.observe_foreign(
            Kind::ForeignEnd {
                boundary: Boundary::Native,
                outcome: foreign_outcome(&result),
            },
            site,
        );
        result
    }

    fn call_library(&mut self, fields: &[Value], site: Site) -> Raised<Value> {
        let (binding, member, item) = self.binding_site(fields, site)?;
        let Some(linked) = self
            .host
            .natives()
            .linked
            .get(&(site.module.0, item))
            .cloned()
        else {
            return Err(self.native_violation(
                site,
                &format!("binding `{}` was not opened at launch", binding.name),
            ));
        };
        let call = call_name(&binding, member);
        self.refuse_nested(&call, site)?;
        if binding.affinity == Affinity::Loader
            && self.host.natives().loader != Some(thread::current().id())
        {
            return Err(self.native_violation(
                site,
                &format!("affinity loader: `{call}` was called from a different OS thread than the one that linked `{}`", binding.library),
            ));
        }
        let function = self.contract_function(&binding, member, site)?;
        let address = match linked.functions.get(member) {
            Some(address) => *address,
            None => linked.cleanups[member - linked.functions.len()],
        };
        let mut prepared = prepare(&function, &fields[2..])
            .map_err(|message| self.native_violation(site, &message))?;
        let code = std::ptr::with_exposed_provenance::<()>(address);
        let callback = function.params.iter().find_map(|cross| match cross {
            Cross::Callback(callback) => Some(callback.clone()),
            _ => None,
        });
        let mut pending: Option<Box<Panic>> = None;
        self.host.natives_mut().running = true;
        let outcome = self.invoke_native(&mut prepared, callback, code, site, &mut pending);
        self.host.natives_mut().running = false;
        let misused = take_misuse(self.host.natives().owner);
        if let Some(mut carrier) = pending {
            carrier.unwind_module = site.module;
            carrier.unwind_span = site.span;
            return Err(carrier);
        }
        if misused {
            return Err(self.native_violation(
                site,
                &format!(
                    "callback duration: a callback of `{call}` was used after the call returned, from another thread, or re-entrantly"
                ),
            ));
        }
        let word = outcome.map_err(|message| self.native_violation(site, &message))?;
        prepared
            .finish(word)
            .map_err(|message| self.native_violation(site, &message))
    }

    /// The function the contract declares for `member`: a declared one, or the cleanup of a resource.
    fn contract_function(&self, binding: &Binding, member: usize, site: Site) -> Raised<Function> {
        if let Some(function) = binding.functions.get(member) {
            return Ok(function.clone());
        }
        let Some(resource) = member
            .checked_sub(binding.functions.len())
            .and_then(|at| binding.resources.get(at))
        else {
            return Err(self.native_violation(site, "the call names no function of the binding"));
        };
        Ok(Function {
            name: format!("{}.close", resource.name),
            symbol: resource.cleanup.clone(),
            params: vec![Cross::Handle],
            returns: Returns::Status,
        })
    }

    fn invoke_native(
        &mut self,
        prepared: &mut Prepared<'_>,
        callback: Option<Callback>,
        code: *const (),
        site: Site,
        pending: &mut Option<Box<Panic>>,
    ) -> Result<Word, String> {
        let (Some(callable), Some(callback)) = (prepared.callable().cloned(), callback) else {
            // SAFETY: the binding's contract is trusted to give the symbol's C signature, which `prepared` was made from.
            return unsafe { prepared.invoke(code, None) };
        };
        let Some(thunk) = thunk(&callback_classes(&callback), callback_reach(&callback)) else {
            return Err("the callback's shape is outside the table".to_string());
        };
        let owner = self.host.natives().owner;
        let mut run = |args: &[Arg]| -> Result<Word, ()> {
            let entered = callback_values(&callback, args)
                .map_err(|message| self.native_violation(site, &message))
                .and_then(|values| self.host.invoke_callback(callable.clone(), values, site))
                .and_then(|value| {
                    callback_word(&callback, &value)
                        .map_err(|message| self.native_violation(site, &message))
                });
            entered.map_err(|panic| {
                pending.get_or_insert(panic);
            })
        };
        with_context(
            owner,
            &mut run,
            callback_abort(&callback),
            // SAFETY: as above.
            |token| unsafe { prepared.invoke(code, Some((thunk, token))) },
        )
    }

    fn native_violation(&self, site: Site, message: &str) -> Box<Panic> {
        self.host
            .raise(site, format!("native contract violated: {message}"))
    }
}

fn call_name(binding: &Binding, member: usize) -> String {
    if let Some(function) = binding.functions.get(member) {
        return format!("{}.{}", binding.name, function.name);
    }
    let resource = member
        .checked_sub(binding.functions.len())
        .and_then(|at| binding.resources.get(at));
    format!(
        "{}.{}.close",
        binding.name,
        resource.map_or("?", |resource| resource.name.as_str())
    )
}

/// The number a wrapper wrote at `at` of a primitive's operands.
fn operand(fields: &[Value], at: usize) -> Option<i64> {
    match fields.get(at) {
        Some(Value::Int(number)) => Some(*number),
        _ => None,
    }
}

#[derive(Debug)]
pub enum DigestArg<'argument> {
    Text(&'argument str),
    Bytes(&'argument [u8]),
    Callable,
    Fixed(FixedInt),
    Raw(RawFloat),
    Other(&'argument dyn std::fmt::Debug),
}

/// A stable name for the arguments a call was made with: the trace holds this, never the bytes.
pub fn digest_args<'argument>(args: impl IntoIterator<Item = DigestArg<'argument>>) -> String {
    let mut text = String::new();
    for arg in args {
        match arg {
            DigestArg::Text(value) => {
                let _ = write!(text, "s{}:{value};", value.len());
            }
            DigestArg::Bytes(bytes) => {
                let _ = write!(text, "b{}:", bytes.len());
                text.extend(bytes.iter().map(|byte| char::from(*byte)));
                text.push(';');
            }
            DigestArg::Callable => text.push_str("fn;"),
            DigestArg::Fixed(value) => {
                let _ = write!(text, "Fixed({value:?});");
            }
            DigestArg::Raw(value) => {
                let _ = write!(text, "Raw({value:?});");
            }
            DigestArg::Other(value) => {
                let _ = write!(text, "{value:?};");
            }
        }
    }
    crate::sha256::sha256_hex(text.as_bytes())[..32].to_string()
}

fn digest(args: &[Value]) -> String {
    digest_args(args.iter().map(|arg| match arg {
        Value::Str(value) => DigestArg::Text(value.as_str()),
        Value::Bytes(bytes) => DigestArg::Bytes(bytes.as_slice()),
        Value::Struct(_) | Value::Fn(_) | Value::Closure(_) | Value::Callback(_) => {
            DigestArg::Callable
        }
        Value::Fixed(value) => DigestArg::Fixed(*value),
        Value::Raw(value) => DigestArg::Raw(*value),
        other => DigestArg::Other(other),
    }))
}
