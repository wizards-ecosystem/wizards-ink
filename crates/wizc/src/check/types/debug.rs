use std::fmt;

use super::{Row, Ty};

#[derive(Clone, Copy)]
enum Value<'ty> {
    Ty(&'ty Ty),
    List(&'ty [Ty]),
    Id(&'static str, u32),
    Number(u32),
    Row(&'ty Row),
}

enum Step<'value> {
    Value(Value<'value>, usize),
    Text(&'static str),
    Indent(usize),
}

impl fmt::Debug for Ty {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut pending = vec![Step::Value(Value::Ty(self), 0)];
        while let Some(step) = pending.pop() {
            match step {
                Step::Text(text) => formatter.write_str(text)?,
                Step::Indent(depth) => {
                    for _ in 0..depth {
                        formatter.write_str("    ")?;
                    }
                }
                Step::Value(value, depth) => match value {
                    Value::Number(number) => fmt::Debug::fmt(&number, formatter)?,
                    Value::Row(row) => fmt::Debug::fmt(row, formatter)?,
                    Value::Id(name, number) => {
                        fields(
                            formatter,
                            &mut pending,
                            depth,
                            (name, ")"),
                            [Value::Number(number)].into_iter(),
                        )?;
                    }
                    Value::List(items) => {
                        fields(
                            formatter,
                            &mut pending,
                            depth,
                            ("[", "]"),
                            items.iter().map(Value::Ty),
                        )?;
                    }
                    Value::Ty(ty) => match ty {
                        Self::Int => formatter.write_str("Int")?,
                        Self::Float => formatter.write_str("Float")?,
                        Self::Fixed(kind) => write!(formatter, "Fixed({kind:?})")?,
                        Self::Raw(kind) => write!(formatter, "Raw({kind:?})")?,
                        Self::Bool => formatter.write_str("Bool")?,
                        Self::Str => formatter.write_str("Str")?,
                        Self::Bytes => formatter.write_str("Bytes")?,
                        Self::Never => formatter.write_str("Never")?,
                        Self::Error => formatter.write_str("Error")?,
                        Self::Tuple(items) => fields(
                            formatter,
                            &mut pending,
                            depth,
                            ("Tuple(", ")"),
                            [Value::List(items)].into_iter(),
                        )?,
                        Self::List(inner)
                        | Self::Set(inner)
                        | Self::Deque(inner)
                        | Self::Heap(inner)
                        | Self::Task(inner)
                        | Self::Chan(inner) => {
                            let start = match ty {
                                Self::List(_) => "List(",
                                Self::Set(_) => "Set(",
                                Self::Deque(_) => "Deque(",
                                Self::Heap(_) => "Heap(",
                                Self::Task(_) => "Task(",
                                Self::Chan(_) => "Chan(",
                                _ => unreachable!(),
                            };
                            fields(
                                formatter,
                                &mut pending,
                                depth,
                                (start, ")"),
                                [Value::Ty(inner)].into_iter(),
                            )?;
                        }
                        Self::Map(key, value) => fields(
                            formatter,
                            &mut pending,
                            depth,
                            ("Map(", ")"),
                            [Value::Ty(key), Value::Ty(value)].into_iter(),
                        )?,
                        Self::Fn(args, result, row) if *row == Row::free() => fields(
                            formatter,
                            &mut pending,
                            depth,
                            ("Fn(", ")"),
                            [Value::List(args), Value::Ty(result)].into_iter(),
                        )?,
                        Self::Fn(args, result, row) => fields(
                            formatter,
                            &mut pending,
                            depth,
                            ("Fn(", ")"),
                            [Value::List(args), Value::Ty(result), Value::Row(row)].into_iter(),
                        )?,
                        Self::Struct(id, args) => fields(
                            formatter,
                            &mut pending,
                            depth,
                            ("Struct(", ")"),
                            [Value::Id("StructId(", id.0), Value::List(args)].into_iter(),
                        )?,
                        Self::Enum(id, args) => fields(
                            formatter,
                            &mut pending,
                            depth,
                            ("Enum(", ")"),
                            [Value::Id("EnumId(", id.0), Value::List(args)].into_iter(),
                        )?,
                        Self::Param(number) | Self::Var(number) => {
                            let start = if matches!(ty, Self::Param(_)) {
                                "Param("
                            } else {
                                "Var("
                            };
                            fields(
                                formatter,
                                &mut pending,
                                depth,
                                (start, ")"),
                                [Value::Number(*number)].into_iter(),
                            )?;
                        }
                    },
                },
            }
        }
        Ok(())
    }
}

fn fields<'pending>(
    formatter: &mut fmt::Formatter<'_>,
    pending: &mut Vec<Step<'pending>>,
    depth: usize,
    delimiters: (&'static str, &'static str),
    values: impl DoubleEndedIterator<Item = Value<'pending>> + ExactSizeIterator,
) -> fmt::Result {
    formatter.write_str(delimiters.0)?;
    if values.len() == 0 {
        return formatter.write_str(delimiters.1);
    }
    pending.push(Step::Text(delimiters.1));
    if formatter.alternate() {
        formatter.write_str("\n")?;
        pending.push(Step::Indent(depth));
        for value in values.rev() {
            pending.push(Step::Text(",\n"));
            pending.push(Step::Value(value, depth + 1));
            pending.push(Step::Indent(depth + 1));
        }
    } else {
        for (index, value) in values.enumerate().rev() {
            pending.push(Step::Value(value, depth));
            if index > 0 {
                pending.push(Step::Text(", "));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
