use crate::machine::Driver;
use crate::prim::{Outcome, done, panic};
use crate::term::Program;
use crate::value::{Raw, Value, Width};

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
