use std::collections::HashMap;
use std::sync::OnceLock;

use crate::code::Rep;
use crate::ids::{EnumId, StructId};
use crate::language::{self, Function, Nominal};
use crate::numeric::{FloatKind, IntKind, NumKind};
use crate::prelude::OPTION;
use crate::run_world::BuiltinDeclaration;

pub(crate) fn results(builtins: &[BuiltinDeclaration]) -> Vec<Rep> {
    builtins
        .iter()
        .map(|builtin| representation(builtin.row, &builtin.row.result))
        .collect()
}

pub(crate) fn representation(row: &Function, written: &str) -> Rep {
    let ty = written
        .strip_prefix("inout ")
        .or_else(|| written.strip_prefix("read "))
        .unwrap_or(written);
    if ty.ends_with('?') {
        return Rep::Enum(OPTION);
    }
    if row.generics.iter().any(|generic| {
        let bound = generic.strip_prefix("resource ").unwrap_or(generic);
        bound.split_once(':').map_or(bound, |(name, _)| name).trim() == ty
    }) {
        return Rep::Any;
    }

    let head = ty.split_once('<').map_or(ty, |(head, _)| head);
    match head {
        "()" => Rep::Unit,
        // The call cannot return, and the register lattice has no uninhabited value kind.
        "Never" => Rep::Any,
        "Float" => Rep::Float,
        "Bool" => Rep::Bool,
        "String" => Rep::Str,
        "Bytes" => Rep::Bytes,
        "List" => Rep::List,
        "Map" => Rep::Map,
        "Set" => Rep::Set,
        "Deque" => Rep::Deque,
        "Heap" => Rep::Heap,
        "Task" => Rep::Task,
        "Channel" => Rep::Chan,
        _ => tuple(ty)
            .or_else(|| scalar(head))
            .or_else(|| nominal(head, row.module))
            .unwrap_or_else(|| {
                language::defect(
                    row.line,
                    format_args!("`{}`: unrecognized signature type `{ty}`", row.name),
                )
            }),
    }
}

fn tuple(ty: &str) -> Option<Rep> {
    let parts = ty.strip_prefix('(')?.strip_suffix(')')?;
    let (mut depth, mut commas) = (0, 0);
    for character in parts.chars() {
        match character {
            '(' | '<' => depth += 1,
            ')' | '>' => depth -= 1,
            ',' if depth == 0 => commas += 1,
            _ => {}
        }
    }
    let arity = commas + u32::from(!parts.trim_end().ends_with(','));
    Some(Rep::Tuple(arity))
}

fn scalar(name: &str) -> Option<Rep> {
    let row = language::scalars()
        .iter()
        .find(|row| row.name == name || row.spellings.iter().any(|spelling| spelling == name))?;
    IntKind::named(&row.name)
        .map(NumKind::Int)
        .or_else(|| FloatKind::named(&row.name).map(NumKind::Raw))
        .map(Rep::of_number)
}

fn nominal(head: &str, module: Option<&str>) -> Option<Rep> {
    type Names = HashMap<(Option<&'static str>, &'static str), Rep>;
    static REPS: OnceLock<Names> = OnceLock::new();
    let reps = REPS.get_or_init(|| {
        let (mut structs, mut enums) = (0, 0);
        language::types()
            .iter()
            .map(|row| {
                let (name, rep) = match row.nominal() {
                    Nominal::Struct(name) => {
                        let rep = Rep::of_struct(StructId(structs));
                        structs += 1;
                        (name, rep)
                    }
                    Nominal::Enum(name, _) => {
                        let rep = Rep::Enum(EnumId(enums));
                        enums += 1;
                        (name, rep)
                    }
                };
                ((row.module, name), rep)
            })
            .collect()
    });
    match head.split_once('.') {
        Some((module, name)) => reps.get(&(Some(module), name)),
        None => reps
            .get(&(module, head))
            .or_else(|| reps.get(&(None, head))),
    }
    .copied()
}
