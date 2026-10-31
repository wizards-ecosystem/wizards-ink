use std::fmt;

use super::{Row, Ty};

#[derive(Clone, Copy)]
enum Value<'a> {
    Ty(&'a Ty),
    List(&'a [Ty]),
    Id(&'static str, u32),
    Number(u32),
    Row(&'a Row),
}

enum Step<'a> {
    Value(Value<'a>, usize),
    Text(&'static str),
    Indent(usize),
}

fn fields<'a>(
    f: &mut fmt::Formatter<'_>,
    pending: &mut Vec<Step<'a>>,
    depth: usize,
    delimiters: (&'static str, &'static str),
    values: impl DoubleEndedIterator<Item = Value<'a>> + ExactSizeIterator,
) -> fmt::Result {
    f.write_str(delimiters.0)?;
    if values.len() == 0 {
        return f.write_str(delimiters.1);
    }
    pending.push(Step::Text(delimiters.1));
    if f.alternate() {
        f.write_str("\n")?;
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

impl fmt::Debug for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut pending = vec![Step::Value(Value::Ty(self), 0)];
        while let Some(step) = pending.pop() {
            match step {
                Step::Text(text) => f.write_str(text)?,
                Step::Indent(depth) => {
                    for _ in 0..depth {
                        f.write_str("    ")?;
                    }
                }
                Step::Value(value, depth) => match value {
                    Value::Number(number) => fmt::Debug::fmt(&number, f)?,
                    Value::Row(row) => fmt::Debug::fmt(row, f)?,
                    Value::Id(name, number) => {
                        fields(
                            f,
                            &mut pending,
                            depth,
                            (name, ")"),
                            [Value::Number(number)].into_iter(),
                        )?;
                    }
                    Value::List(items) => {
                        fields(
                            f,
                            &mut pending,
                            depth,
                            ("[", "]"),
                            items.iter().map(Value::Ty),
                        )?;
                    }
                    Value::Ty(ty) => match ty {
                        Self::Int => f.write_str("Int")?,
                        Self::Float => f.write_str("Float")?,
                        Self::Fixed(kind) => write!(f, "Fixed({kind:?})")?,
                        Self::Raw(kind) => write!(f, "Raw({kind:?})")?,
                        Self::Bool => f.write_str("Bool")?,
                        Self::Str => f.write_str("Str")?,
                        Self::Bytes => f.write_str("Bytes")?,
                        Self::Never => f.write_str("Never")?,
                        Self::Error => f.write_str("Error")?,
                        Self::Tuple(items) => fields(
                            f,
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
                                f,
                                &mut pending,
                                depth,
                                (start, ")"),
                                [Value::Ty(inner)].into_iter(),
                            )?;
                        }
                        Self::Map(key, value) => fields(
                            f,
                            &mut pending,
                            depth,
                            ("Map(", ")"),
                            [Value::Ty(key), Value::Ty(value)].into_iter(),
                        )?,
                        Self::Fn(args, result, row) if *row == Row::free() => fields(
                            f,
                            &mut pending,
                            depth,
                            ("Fn(", ")"),
                            [Value::List(args), Value::Ty(result)].into_iter(),
                        )?,
                        Self::Fn(args, result, row) => fields(
                            f,
                            &mut pending,
                            depth,
                            ("Fn(", ")"),
                            [Value::List(args), Value::Ty(result), Value::Row(row)].into_iter(),
                        )?,
                        Self::Struct(id, args) => fields(
                            f,
                            &mut pending,
                            depth,
                            ("Struct(", ")"),
                            [Value::Id("StructId(", id.0), Value::List(args)].into_iter(),
                        )?,
                        Self::Enum(id, args) => fields(
                            f,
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
                                f,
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

#[cfg(test)]
mod tests;
