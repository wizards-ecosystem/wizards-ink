use std::fmt;
use std::io;

use serde_json::Value;

use super::{
    CompilerControl, CompilerError, CompilerUsage, LOGICAL_NODE_BYTES, LOGICAL_SLOT_BYTES,
    logical_capacity_growth, materialize,
};

#[cfg(test)]
mod tests;

enum Step<'value> {
    Value(&'value Value),
    Array(std::slice::Iter<'value, Value>, bool),
    Object(serde_json::map::Iter<'value>, bool),
}

/// One metered compiler answer assembled without intermediate output buffers.
pub struct CompilerAnswer<'control> {
    control: &'control CompilerControl,
    output: Vec<u8>,
    output_capacity: u64,
    refusal: Option<CompilerError>,
}

impl fmt::Debug for CompilerAnswer<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CompilerAnswer")
            .finish_non_exhaustive()
    }
}

struct CompactAnswer<'pending, 'control> {
    control: &'control CompilerControl,
    output: CompilerAnswer<'control>,
    pending: Vec<Step<'pending>>,
    pending_capacity: u64,
}

pub(crate) fn prepare(control: &CompilerControl, value: &Value) -> Result<String, CompilerError> {
    let mut answer = CompactAnswer {
        control,
        output: CompilerAnswer::new(control)?,
        pending: Vec::new(),
        pending_capacity: 0,
    };
    answer.push(Step::Value(value))?;
    while !answer.pending.is_empty() {
        match answer.pending.pop().expect("a pending JSON step") {
            Step::Value(value) => {
                control.charge_work(1)?;
                match value {
                    Value::Null => answer.append("null")?,
                    Value::Bool(value) => answer.append(if *value { "true" } else { "false" })?,
                    Value::Number(number) => {
                        control.charge_work(1)?;
                        let text = control.format_text(format_args!("{number}"))?;
                        answer.append(&text)?;
                    }
                    Value::String(text) => answer.string(text)?,
                    Value::Array(values) => {
                        answer.append("[")?;
                        answer.push(Step::Array(values.iter(), true))?;
                    }
                    Value::Object(values) => {
                        answer.append("{")?;
                        answer.push(Step::Object(values.iter(), true))?;
                    }
                }
            }
            Step::Array(mut values, first) => {
                if let Some(value) = values.next() {
                    if !first {
                        answer.append(",")?;
                    }
                    answer.push(Step::Array(values, false))?;
                    answer.push(Step::Value(value))?;
                } else {
                    answer.append("]")?;
                }
            }
            Step::Object(mut values, first) => {
                if let Some((key, value)) = values.next() {
                    if !first {
                        answer.append(",")?;
                    }
                    control.charge_work(1)?;
                    answer.string(key)?;
                    answer.append(":")?;
                    answer.push(Step::Object(values, false))?;
                    answer.push(Step::Value(value))?;
                } else {
                    answer.append("}")?;
                }
            }
        }
    }
    control.poll()?;
    answer.output.finish()
}

pub(crate) fn prepare_text(control: &CompilerControl, text: &str) -> Result<String, CompilerError> {
    let mut answer = CompilerAnswer::new(control)?;
    answer.push_str(text)?;
    answer.finish()
}

impl<'control> CompilerAnswer<'control> {
    pub(crate) fn new(control: &'control CompilerControl) -> Result<Self, CompilerError> {
        control.charge(CompilerUsage::default())?;
        Ok(Self {
            control,
            output: Vec::new(),
            output_capacity: 0,
            refusal: None,
        })
    }

    pub fn push_str(&mut self, text: &str) -> Result<(), CompilerError> {
        self.push_bytes(text.as_bytes())
    }

    fn push_bytes(&mut self, bytes: &[u8]) -> Result<(), CompilerError> {
        let answer_bytes = u64::try_from(bytes.len())
            .map_err(|_| self.control.stop_error(self.control.budget_error()))?;
        let first_output_allocation = self.output_capacity == 0 && !bytes.is_empty();
        materialize::append_bytes_with_charge(
            self.control,
            &mut self.output,
            &mut self.output_capacity,
            bytes,
            CompilerUsage {
                work: u64::from(first_output_allocation),
                answer_bytes,
                ..CompilerUsage::default()
            },
        )
    }

    pub fn push_format(&mut self, arguments: fmt::Arguments<'_>) -> Result<(), CompilerError> {
        self.push_with(|writer| fmt::write(writer, arguments))
    }

    pub fn push_with(
        &mut self,
        render: impl FnOnce(&mut Self) -> fmt::Result,
    ) -> Result<(), CompilerError> {
        self.control.poll()?;
        let control = self.control.clone();
        let result = materialize::run_external_callback(&control, || render(self));
        materialize::finish_format(self.control, result, self.refusal.as_ref())
    }

    pub fn push_json_pretty<T: serde::Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(), CompilerError> {
        self.push_json_with(value, serde_json::ser::PrettyFormatter::new())
    }

    pub fn push_json<T: serde::Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(), CompilerError> {
        self.push_json_with(value, serde_json::ser::CompactFormatter)
    }

    fn push_json_with<T: serde::Serialize + ?Sized>(
        &mut self,
        value: &T,
        formatter: impl serde_json::ser::Formatter,
    ) -> Result<(), CompilerError> {
        self.control.poll()?;
        let control = self.control.clone();
        let mut writer = JsonWriter {
            answer: self,
            refusal: None,
        };
        let result = materialize::run_external_callback(&control, || {
            let mut serializer = serde_json::Serializer::with_formatter(&mut writer, formatter);
            value.serialize(&mut serializer)
        });
        if let Some(error) = writer.refusal {
            return Err(error);
        }
        match result {
            Ok(()) => self.control.poll(),
            Err(_) => Err(self.control.stop_error(CompilerError::Invalidated)),
        }
    }

    pub fn finish(self) -> Result<String, CompilerError> {
        self.control.charge(CompilerUsage::default())?;
        Ok(String::from_utf8(self.output).expect("compiler answer was not UTF-8"))
    }
}

impl fmt::Write for CompilerAnswer<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if self.refusal.is_some() {
            return Err(fmt::Error);
        }
        match self.push_str(text) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.refusal.get_or_insert(error);
                Err(fmt::Error)
            }
        }
    }
}

struct JsonWriter<'answer, 'compiler_answer> {
    answer: &'answer mut CompilerAnswer<'compiler_answer>,
    refusal: Option<CompilerError>,
}

impl JsonWriter<'_, '_> {
    fn refused(&mut self, error: CompilerError) -> io::Error {
        self.refusal.get_or_insert(error);
        io::Error::other("compiler answer refused")
    }
}

impl io::Write for JsonWriter<'_, '_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.refusal.is_some() {
            return Err(io::Error::other("compiler answer refused"));
        }
        match self.answer.push_bytes(bytes) {
            Ok(()) => Ok(bytes.len()),
            Err(error) => Err(self.refused(error)),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(error) = self.answer.control.stop_reason() {
            return Err(self.refused(error));
        }
        Ok(())
    }
}

impl<'pending> CompactAnswer<'pending, '_> {
    fn push(&mut self, step: Step<'pending>) -> Result<(), CompilerError> {
        let required = self
            .pending
            .len()
            .checked_add(1)
            .ok_or_else(|| self.control.stop_error(self.control.budget_error()))?;
        let required = u64::try_from(required)
            .map_err(|_| self.control.stop_error(self.control.budget_error()))?;
        let next = logical_capacity_growth(self.pending_capacity, required)
            .ok_or_else(|| self.control.stop_error(self.control.budget_error()))?;
        let storage = (next - self.pending_capacity)
            .checked_mul(LOGICAL_SLOT_BYTES)
            .and_then(|slots| slots.checked_add(LOGICAL_NODE_BYTES))
            .ok_or_else(|| self.control.stop_error(self.control.budget_error()))?;
        let copied = if next > self.pending_capacity {
            u64::try_from(self.pending.len())
                .map_err(|_| self.control.stop_error(self.control.budget_error()))?
        } else {
            0
        };
        let work = copied
            .checked_add(1)
            .and_then(|work| work.checked_add(u64::from(self.pending_capacity == 0)))
            .ok_or_else(|| self.control.stop_error(self.control.budget_error()))?;
        let capacity = usize::try_from(next)
            .map_err(|_| self.control.stop_error(self.control.budget_error()))?;
        let additional = capacity
            .checked_sub(self.pending.len())
            .ok_or_else(|| self.control.stop_error(CompilerError::Invalidated))?;
        self.control.charge(CompilerUsage {
            work,
            storage,
            ..CompilerUsage::default()
        })?;
        self.pending
            .try_reserve_exact(additional)
            .map_err(|_| self.control.stop_error(CompilerError::AllocationFailed))?;
        self.pending_capacity = next;
        self.control.poll()?;
        self.pending.push(step);
        Ok(())
    }

    fn append(&mut self, text: &str) -> Result<(), CompilerError> {
        self.output.push_str(text)
    }

    fn string(&mut self, text: &str) -> Result<(), CompilerError> {
        const CONTROLS: [&str; 32] = [
            "\\u0000", "\\u0001", "\\u0002", "\\u0003", "\\u0004", "\\u0005", "\\u0006", "\\u0007",
            "\\b", "\\t", "\\n", "\\u000b", "\\f", "\\r", "\\u000e", "\\u000f", "\\u0010",
            "\\u0011", "\\u0012", "\\u0013", "\\u0014", "\\u0015", "\\u0016", "\\u0017", "\\u0018",
            "\\u0019", "\\u001a", "\\u001b", "\\u001c", "\\u001d", "\\u001e", "\\u001f",
        ];
        self.append("\"")?;
        let mut start = 0;
        for index in 0..text.len() {
            self.control.charge_work(1)?;
            let byte = text.as_bytes()[index];
            let escape = match byte {
                b'"' => "\\\"",
                b'\\' => "\\\\",
                0..=31 => CONTROLS[byte as usize],
                _ => continue,
            };
            self.control.charge_work(1)?;
            if start != index {
                self.append(&text[start..index])?;
            }
            self.append(escape)?;
            start = index + 1;
        }
        if start != text.len() {
            self.append(&text[start..])?;
        }
        self.append("\"")
    }
}
