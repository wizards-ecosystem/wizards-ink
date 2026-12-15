use crate::machine::Driver;
use crate::prim::{Outcome, done, panic};
use crate::term::Program;
use crate::value::{Raw, Tag, Value, Width};

#[derive(Clone, Copy, Debug)]
pub enum Trust {
    Trusted,
    Opaque,
}

#[derive(Clone, Copy, Debug)]
pub enum Answer {
    Twin,
    Library,
}

#[derive(Debug)]
pub struct Binding {
    pub module: u32,
    pub item: u32,
    pub name: String,
    pub trust: Trust,
    pub twin: bool,
    pub members: Vec<Member>,
}

#[derive(Debug)]
pub struct Member {
    pub name: String,
    pub parameters: Vec<Parameter>,
}

#[derive(Clone, Copy, Debug)]
pub enum Parameter {
    Bool,
    Integer(Option<Width>),
    Float,
    F32,
    F64,
    Handle,
    Text,
    Bytes,
    Callback,
}

impl Parameter {
    fn check(self, value: &Value) -> Result<(), String> {
        match (self, value) {
            (Self::Bool, Value::Bool(_))
            | (Self::Integer(None), Value::Int(_))
            | (Self::Float, Value::Float(_))
            | (Self::F32, Value::Raw(Raw::F32(_)))
            | (Self::F64, Value::Raw(Raw::F64(_)))
            | (Self::Bytes, Value::Bytes(_)) => Ok(()),
            (Self::Integer(Some(width)), Value::Fixed(found, _)) if width == *found => Ok(()),
            (Self::Text, Value::Str(text)) => match text.find('\0') {
                Some(at) => Err(format!("the String has a NUL at byte {at}")),
                None => Ok(()),
            },
            (Self::Handle, Value::Int(handle)) => {
                if *handle > 0 {
                    Ok(())
                } else {
                    Err("the handle is null or closed".to_owned())
                }
            }
            (Self::Callback, Value::Datum(callback))
                if matches!(
                    callback.fields.first(),
                    Some(Value::Fn(_) | Value::Closure(_))
                ) =>
            {
                Ok(())
            }
            _ => Err("the argument disagrees with its declared type".to_owned()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ComponentOp {
    Instantiate,
    Call,
    Close,
}

#[derive(Clone, Copy, Debug)]
pub struct ComponentCall<'call> {
    pub module: u32,
    pub item: u32,
    pub action: Action<'call>,
    pub option: u32,
    pub result: u32,
}

#[derive(Clone, Copy, Debug)]
pub enum Action<'call> {
    Instantiate,
    Call {
        target: Target,
        member: usize,
        arguments: &'call [Value],
    },
    Close(u64),
    Release(u64),
}

#[derive(Clone, Copy, Debug)]
pub enum Target {
    Instance(u64),
    Method { handle: u64, index: usize },
}

#[derive(Debug)]
pub enum ComponentError {
    Rejected(String),
    Panic(String),
    Trap(String),
    Fuel(u64),
    Invalid(&'static str),
}

pub(crate) fn component(
    program: &Program,
    driver: &mut dyn Driver,
    module: u32,
    op: ComponentOp,
    arguments: &[Value],
    transferred: &mut Vec<Tag>,
) -> Outcome {
    let operands = match arguments {
        [Value::Tuple(operands)] => operands.as_slice(),
        [Value::Int(_)] => arguments,
        _ => return Outcome::Undefined("a component primitive without its operands"),
    };
    let [Value::Int(item), fields @ ..] = operands else {
        return Outcome::Undefined("a component primitive without its declaration");
    };
    let Ok(item) = u32::try_from(*item) else {
        return Outcome::Undefined("an invalid component declaration index");
    };
    let action = match (op, fields) {
        (ComponentOp::Instantiate, []) => Action::Instantiate,
        (
            ComponentOp::Call,
            [
                Value::Int(member),
                Value::Int(method),
                Value::Int(target),
                args @ ..,
            ],
        ) if *member >= 0 && *method >= 0 && *target > 0 => Action::Call {
            target: if *method == 0 {
                Target::Instance(*target as u64)
            } else {
                Target::Method {
                    handle: *target as u64,
                    index: (*method - 1) as usize,
                }
            },
            member: *member as usize,
            arguments: args,
        },
        (ComponentOp::Close, [Value::Int(0), Value::Int(instance)]) if *instance > 0 => {
            Action::Close(*instance as u64)
        }
        (ComponentOp::Close, [Value::Int(kind), Value::Int(handle)])
            if *kind > 0 && *handle > 0 =>
        {
            Action::Release(*handle as u64)
        }
        _ => return Outcome::Undefined("invalid operands for a component operation"),
    };
    let request = ComponentCall {
        module,
        item,
        action,
        option: program.option,
        result: program.result,
    };
    let result = driver.component(request);
    if let Action::Call { arguments, .. } = action
        && !matches!(
            result,
            Err(ComponentError::Rejected(_) | ComponentError::Invalid(_))
        )
    {
        // A borrow crosses as an integer. Only a whole owned argument carries a tag.
        transferred.extend(arguments.iter().filter_map(|value| match value {
            Value::Datum(wrapper) => wrapper.tag,
            _ => None,
        }));
    }
    match result {
        Ok(value) => done(value),
        Err(ComponentError::Rejected(message)) => Outcome::Failed {
            fail: crate::prim::Fail::Panic(message),
            rest: arguments.to_vec(),
        },
        Err(ComponentError::Panic(message)) => panic(message),
        Err(ComponentError::Trap(message)) => Outcome::Failed {
            fail: crate::prim::Fail::ComponentTrap(message),
            rest: vec![],
        },
        Err(ComponentError::Fuel(limit)) => Outcome::Failed {
            fail: crate::prim::Fail::ComponentFuel(limit),
            rest: vec![],
        },
        Err(ComponentError::Invalid(message)) => Outcome::Undefined(message),
    }
}

impl Member {
    fn check(&self, arguments: &[Value]) -> Result<(), String> {
        if arguments.len() != self.parameters.len() {
            return Err(format!(
                "`{}` takes {} arguments, not {}",
                self.name,
                self.parameters.len(),
                arguments.len()
            ));
        }
        for (index, (parameter, value)) in self.parameters.iter().zip(arguments).enumerate() {
            parameter
                .check(value)
                .map_err(|error| format!("argument {} of `{}`: {error}", index + 1, self.name))?;
        }
        Ok(())
    }
}

pub(crate) fn native_twin(
    program: &Program,
    driver: &mut dyn Driver,
    module: u32,
    arguments: &[Value],
) -> Outcome {
    let [Value::Tuple(operands)] = arguments else {
        return Outcome::Undefined("a native call without its argument tuple");
    };
    let [Value::Int(item), Value::Int(member), arguments @ ..] = operands.as_slice() else {
        return Outcome::Undefined("a native call without binding and member indices");
    };
    let Some(binding) = program
        .bindings
        .iter()
        .find(|binding| binding.module == module && i64::from(binding.item) == *item)
    else {
        return Outcome::Undefined("a native call without its declaration");
    };
    let Some(function) = usize::try_from(*member)
        .ok()
        .and_then(|id| binding.members.get(id))
    else {
        return Outcome::Undefined("a native call without its member");
    };
    let call = format!("{}.{}", binding.name, function.name);
    match driver.native(&call, binding.trust, arguments) {
        Err(error) => panic(format!("native call `{call}` failed: {error}")),
        Ok(Answer::Library) => Outcome::Undefined("a native library in the simulation driver"),
        Ok(Answer::Twin) if !binding.twin => panic(format!(
            "error[native-twin-none]: binding `{}` declares `twin none`, and a simulated run never loads native code",
            binding.name
        )),
        Ok(Answer::Twin) => match function.check(arguments) {
            Ok(()) => done(Value::Bool(true)),
            Err(message) => panic(format!("native contract violated: {message}")),
        },
    }
}
