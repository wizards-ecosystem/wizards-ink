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
                    Value::Ty(ty) => write_ty(formatter, &mut pending, ty, depth)?,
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

fn write_ty<'ty>(
    formatter: &mut fmt::Formatter<'_>,
    pending: &mut Vec<Step<'ty>>,
    ty: &'ty Ty,
    depth: usize,
) -> fmt::Result {
    match ty {
        Ty::Int => formatter.write_str("Int"),
        Ty::Float => formatter.write_str("Float"),
        Ty::Fixed(kind) => write!(formatter, "Fixed({kind:?})"),
        Ty::Raw(kind) => write!(formatter, "Raw({kind:?})"),
        Ty::Bool => formatter.write_str("Bool"),
        Ty::Str => formatter.write_str("Str"),
        Ty::Bytes => formatter.write_str("Bytes"),
        Ty::Never => formatter.write_str("Never"),
        Ty::Error => formatter.write_str("Error"),
        Ty::Tuple(items) => fields(
            formatter,
            pending,
            depth,
            ("Tuple(", ")"),
            [Value::List(items)].into_iter(),
        ),
        Ty::List(inner)
        | Ty::Set(inner)
        | Ty::Deque(inner)
        | Ty::Heap(inner)
        | Ty::Task(inner)
        | Ty::Chan(inner) => {
            let start = match ty {
                Ty::List(_) => "List(",
                Ty::Set(_) => "Set(",
                Ty::Deque(_) => "Deque(",
                Ty::Heap(_) => "Heap(",
                Ty::Task(_) => "Task(",
                Ty::Chan(_) => "Chan(",
                _ => unreachable!("a single-element type"),
            };
            fields(
                formatter,
                pending,
                depth,
                (start, ")"),
                [Value::Ty(inner)].into_iter(),
            )
        }
        Ty::Map(key, value) => fields(
            formatter,
            pending,
            depth,
            ("Map(", ")"),
            [Value::Ty(key), Value::Ty(value)].into_iter(),
        ),
        Ty::Fn(args, result, row) if *row == Row::free() => fields(
            formatter,
            pending,
            depth,
            ("Fn(", ")"),
            [Value::List(args), Value::Ty(result)].into_iter(),
        ),
        Ty::Fn(args, result, row) => fields(
            formatter,
            pending,
            depth,
            ("Fn(", ")"),
            [Value::List(args), Value::Ty(result), Value::Row(row)].into_iter(),
        ),
        Ty::Struct(id, args) => fields(
            formatter,
            pending,
            depth,
            ("Struct(", ")"),
            [Value::Id("StructId(", id.0), Value::List(args)].into_iter(),
        ),
        Ty::Enum(id, args) => fields(
            formatter,
            pending,
            depth,
            ("Enum(", ")"),
            [Value::Id("EnumId(", id.0), Value::List(args)].into_iter(),
        ),
        Ty::Param(number) | Ty::Var(number) => {
            let start = if matches!(ty, Ty::Param(_)) {
                "Param("
            } else {
                "Var("
            };
            fields(
                formatter,
                pending,
                depth,
                (start, ")"),
                [Value::Number(*number)].into_iter(),
            )
        }
    }
}

#[cfg(test)]
mod tests;
