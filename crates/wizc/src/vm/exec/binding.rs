use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;
use std::thread;

use crate::check::world::Builtin;
use crate::execution::FailureCause;
use crate::foreign::binding::{Affinity, Binding, Callback, Cross, Function, Returns};
use crate::foreign::component::Sources;
use crate::foreign::native::call::{
    Prepared, callback_abort, callback_classes, callback_reach, callback_values, callback_word,
    prepare,
};
use crate::foreign::native::callbacks::{take_retained_use, thunk, with_context};
use crate::foreign::native::libraries::{Linked, Refusal, link};
use crate::foreign::native::shapes::{Arg, Value as Word};
use crate::interp::Panic;
use crate::interp::builtins::{BuiltinFailure, BuiltinSuccess, Outcome};
use crate::interp::value::Value;
use crate::runtime::observations::{Boundary, ForeignOutcome, Kind};
use crate::runtime::{NativeAnswer, RuntimeDriver};

use super::{Site, Vm};

type Raised<T> = Result<T, Box<Panic>>;

const TWIN_NONE: &str = "native-twin-none";

/// The libraries a launch opened, by module and item of the binding, and whether a binding call is running.
#[derive(Default)]
pub(crate) struct Natives {
    linked: BTreeMap<(u32, u32), Linked>,
    running: bool,
}

impl Vm<'_> {
    /// Opens the library of every binding the program declares, each checked against the lock first; a driver that never loads native code opens none.
    pub fn link_bindings(&mut self, sources: Option<&Sources>) -> Result<(), Refusal> {
        if !self.driver.loads_native() {
            return Ok(());
        }
        for site in &self.program.bindings {
            let linked = link(sources, &site.binding)?;
            self.natives
                .linked
                .insert((site.module.0, site.item), linked);
        }
        Ok(())
    }

    pub(super) fn native(&mut self, kind: Builtin, args: &[Value], site: Site) -> Outcome {
        let result = match args {
            [Value::Tuple(fields)] => {
                let fields = fields.to_vec();
                match kind {
                    Builtin::NativeTwin => self.native_twin(&fields, site),
                    _ => self.native_call(&fields, site),
                }
            }
            _ => Err(self.native_violation(site, "a primitive takes its operands as one value")),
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

    fn binding_site(&self, fields: &[Value], site: Site) -> Raised<(Arc<Binding>, usize, u32)> {
        let item = operand(fields, 0).and_then(|item| u32::try_from(item).ok());
        let member = operand(fields, 1).and_then(|member| usize::try_from(member).ok());
        let found = item.zip(member).and_then(|(item, member)| {
            self.program
                .bindings
                .iter()
                .find(|candidate| candidate.module == site.module && candidate.item == item)
                .map(|candidate| (Arc::clone(&candidate.binding), member, item))
        });
        found.ok_or_else(|| {
            self.native_violation(site, "this is not the call of a binding declaration")
        })
    }

    fn native_twin(&mut self, fields: &[Value], site: Site) -> Raised<Value> {
        let (binding, member, _) = self.binding_site(fields, site)?;
        let call = call_name(&binding, member);
        let digest = digest(&fields[2..]);
        match self.driver.native(&call, &digest) {
            Ok(NativeAnswer::Library) => Ok(Value::Bool(false)),
            Ok(NativeAnswer::Twin) if binding.twin.is_some() => Ok(Value::Bool(true)),
            Ok(NativeAnswer::Twin) => Err(self.raise_boxed(
                site.module,
                site.span,
                format!(
                    "error[{TWIN_NONE}]: binding `{}` declares `twin none`, and a simulated run never loads native code",
                    binding.name
                ),
            )),
            Err(error) => Err(self.raise_boxed(
                site.module,
                site.span,
                format!("native call `{call}` failed: {error}"),
            )),
        }
    }

    fn native_call(&mut self, fields: &[Value], site: Site) -> Raised<Value> {
        let (binding, member, item) = self.binding_site(fields, site)?;
        let Some(linked) = self.natives.linked.get(&(site.module.0, item)).cloned() else {
            return Err(self.native_violation(
                site,
                &format!("binding `{}` was not opened at launch", binding.name),
            ));
        };
        let call = call_name(&binding, member);
        if self.natives.running {
            return Err(self.native_violation(
                site,
                &format!("reentrancy none: `{call}` was called from inside a callback of another binding call"),
            ));
        }
        if binding.affinity == Affinity::Loader
            && thread::current().id() != linked.library.loader_thread()
        {
            return Err(self.native_violation(
                site,
                &format!("affinity loader: `{call}` was called from a different OS thread than the one that loaded `{}`", binding.library),
            ));
        }
        let (function, address) = self.binding_function(&binding, &linked, member, site)?;
        let mut prepared = prepare(&function, &fields[2..])
            .map_err(|message| self.native_violation(site, &message))?;
        let code = std::ptr::with_exposed_provenance::<()>(address);
        let callback = function.params.iter().find_map(|cross| match cross {
            Cross::Callback(callback) => Some(callback.clone()),
            _ => None,
        });
        let mut pending: Option<Box<Panic>> = None;
        self.natives.running = true;
        self.observe_foreign(Kind::ForeignBegin {
            boundary: Boundary::Native,
        });
        let outcome = self.invoke_native(&mut prepared, callback, code, site, &mut pending);
        self.natives.running = false;
        self.observe_foreign(Kind::ForeignEnd {
            boundary: Boundary::Native,
            outcome: match &pending {
                Some(panic) if matches!(panic.cause, FailureCause::ResourceLimit(_)) => {
                    ForeignOutcome::ResourceLimit
                }
                Some(_) => ForeignOutcome::Panic,
                None if outcome.is_err() => ForeignOutcome::Panic,
                None => ForeignOutcome::Returned,
            },
        });
        if let Some(mut carrier) = pending {
            carrier.unwind_module = site.module;
            carrier.unwind_span = site.span;
            return Err(carrier);
        }
        if take_retained_use() {
            return Err(self.native_violation(
                site,
                &format!(
                    "callback duration: a callback of `{call}` was used after the call returned"
                ),
            ));
        }
        let word = outcome.map_err(|message| self.native_violation(site, &message))?;
        prepared
            .finish(word)
            .map_err(|message| self.native_violation(site, &message))
    }

    fn binding_function(
        &self,
        binding: &Binding,
        linked: &Linked,
        member: usize,
        site: Site,
    ) -> Raised<(Function, usize)> {
        if let Some(function) = binding.functions.get(member) {
            return Ok((function.clone(), linked.functions[member]));
        }
        let at = member - binding.functions.len();
        let Some(resource) = binding.resources.get(at) else {
            return Err(self.native_violation(site, "the call names no function of the binding"));
        };
        let cleanup = Function {
            name: format!("{}.close", resource.name),
            symbol: resource.cleanup.clone(),
            params: vec![Cross::Handle],
            returns: Returns::Status,
        };
        Ok((cleanup, linked.cleanups[at]))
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
        let mut run = |args: &[Arg]| -> Result<Word, ()> {
            let entered = callback_values(&callback, args)
                .map_err(|message| self.native_violation(site, &message))
                .and_then(|values| self.enter_dirty(callable.clone(), values))
                .and_then(|value| {
                    callback_word(&callback, &value)
                        .map_err(|message| self.native_violation(site, &message))
                });
            entered.map_err(|panic| {
                pending.get_or_insert(panic);
            })
        };
        let (word, _) = with_context(
            &mut run,
            callback_reach(&callback),
            callback_abort(&callback),
            // SAFETY: as above.
            |token| unsafe { prepared.invoke(code, Some((thunk, token))) },
        );
        word
    }

    fn native_violation(&self, site: Site, message: &str) -> Box<Panic> {
        self.raise_boxed(
            site.module,
            site.span,
            format!("native contract violated: {message}"),
        )
    }
}

fn call_name(binding: &Binding, member: usize) -> String {
    match binding.functions.get(member) {
        Some(function) => format!("{}.{}", binding.name, function.name),
        None => format!("{}.close", binding.name),
    }
}

fn operand(fields: &[Value], at: usize) -> Option<i64> {
    match fields.get(at) {
        Some(Value::Int(number)) => Some(*number),
        _ => None,
    }
}

/// A stable name for the arguments a call was made with: the trace holds this, never the bytes.
fn digest(args: &[Value]) -> String {
    let mut text = String::new();
    for arg in args {
        match arg {
            Value::Str(value) => {
                let _ = write!(text, "s{}:{};", value.as_str().len(), value.as_str());
            }
            Value::Bytes(bytes) => {
                let _ = write!(text, "b{}:", bytes.len());
                text.extend(bytes.as_slice().iter().map(|byte| char::from(*byte)));
                text.push(';');
            }
            Value::Struct { .. } | Value::Fn(_) | Value::Closure(_) => text.push_str("fn;"),
            other => {
                let _ = write!(text, "{other:?};");
            }
        }
    }
    crate::sha256::sha256_hex(text.as_bytes())[..32].to_string()
}
