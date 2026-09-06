use serde_json::Value;

use super::{CompilerControl, CompilerError, CompilerUsage, LOGICAL_NODE_BYTES, materialize};

#[cfg(test)]
mod tests;

enum Step<'a> {
    Value(&'a Value),
    Array(std::slice::Iter<'a, Value>, bool),
    Object(serde_json::map::Iter<'a>, bool),
}

struct Answer<'a, 'c> {
    control: &'c CompilerControl,
    output: String,
    output_capacity: u64,
    pending: Vec<Step<'a>>,
    pending_capacity: u64,
}

pub(crate) fn prepare(control: &CompilerControl, value: &Value) -> Result<String, CompilerError> {
    control.poll()?;
    let mut answer = Answer {
        control,
        output: String::new(),
        output_capacity: 0,
        pending: Vec::new(),
        pending_capacity: 0,
    };
    answer.push(Step::Value(value))?;
    while !answer.pending.is_empty() {
        control.charge_work(1)?;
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
    Ok(answer.output)
}

impl<'a> Answer<'a, '_> {
    fn push(&mut self, step: Step<'a>) -> Result<(), CompilerError> {
        self.control.charge_storage(LOGICAL_NODE_BYTES)?;
        let required = self
            .pending
            .len()
            .checked_add(1)
            .ok_or_else(|| self.control.stop_error(self.control.budget_error()))?;
        self.control
            .reserve_vec(&mut self.pending, &mut self.pending_capacity, required)?;
        self.pending.push(step);
        Ok(())
    }

    fn append(&mut self, text: &str) -> Result<(), CompilerError> {
        let bytes = u64::try_from(text.len())
            .map_err(|_| self.control.stop_error(self.control.budget_error()))?;
        self.control.charge(CompilerUsage {
            answer_bytes: bytes,
            ..CompilerUsage::default()
        })?;
        materialize::append_text(
            self.control,
            &mut self.output,
            &mut self.output_capacity,
            text,
        )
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
