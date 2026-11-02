use crate::check::types::Ty;
use crate::check::world::BuiltinSig;
use crate::check::world::builtins::Builtin as B;
use crate::check::world::materialize::{
    WorldProducer, leaf, map, nominal, signature, tuple, unary,
};

use super::OPTION;

pub(super) fn append<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    list_elements(meter, signatures, capacity)?;
    list_order(meter, signatures, capacity)?;
    maps(meter, signatures, capacity)?;
    sets(meter, signatures, capacity)?;
    deques(meter, signatures, capacity)?;
    heaps(meter, signatures, capacity)?;
    Ok(())
}

fn list_elements<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "push",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?,
                leaf(meter, || Ty::Param(0))?
            ],
            tuple(meter, sequence![meter; ])?,
            B::ListPush
        )?,
        signature(
            meter,
            "pop",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?,
            B::ListPop
        )?,
        signature(
            meter,
            "len",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?],
            leaf(meter, || Ty::Int)?,
            B::ListLen
        )?,
        signature(
            meter,
            "contains",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?,
                leaf(meter, || Ty::Param(0))?
            ],
            leaf(meter, || Ty::Bool)?,
            B::ListContains
        )?,
        signature(
            meter,
            "swap",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?,
                leaf(meter, || Ty::Int)?,
                leaf(meter, || Ty::Int)?
            ],
            tuple(meter, sequence![meter; ])?,
            B::ListSwap
        )?,
        signature(
            meter,
            "get",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?,
                leaf(meter, || Ty::Int)?
            ],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?,
            B::ListGet
        )?
    ];
    Ok(())
}

fn list_order<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "sort",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?],
            tuple(meter, sequence![meter; ])?,
            B::ListSort
        )?,
        signature(
            meter,
            "join",
            0,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Str)?, Ty::List)?,
                leaf(meter, || Ty::Str)?
            ],
            leaf(meter, || Ty::Str)?,
            B::ListJoin
        )?,
        signature(
            meter,
            "concat",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?,
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?
            ],
            unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?,
            B::ListConcat
        )?,
        signature(
            meter,
            "index_of",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?,
                leaf(meter, || Ty::Param(0))?
            ],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Int)?], Ty::Enum)?,
            B::ListIndexOf
        )?,
        signature(
            meter,
            "insertion_point",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?,
                leaf(meter, || Ty::Param(0))?
            ],
            leaf(meter, || Ty::Int)?,
            B::ListInsertionPoint
        )?,
        signature(
            meter,
            "sorted",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?],
            unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?,
            B::ListSorted
        )?,
        signature(
            meter,
            "min",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?,
            B::ListMin
        )?,
        signature(
            meter,
            "max",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?,
            B::ListMax
        )?
    ];
    Ok(())
}

fn maps<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "len",
            2,
            sequence![
                meter;
                map(meter, leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?)?
            ],
            leaf(meter, || Ty::Int)?,
            B::MapLen
        )?,
        signature(
            meter,
            "contains_key",
            2,
            sequence![
                meter;
                map(meter, leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?)?,
                leaf(meter, || Ty::Param(0))?
            ],
            leaf(meter, || Ty::Bool)?,
            B::MapContainsKey
        )?,
        signature(
            meter,
            "remove",
            2,
            sequence![
                meter;
                map(meter, leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?)?,
                leaf(meter, || Ty::Param(0))?
            ],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Param(1))?], Ty::Enum)?,
            B::MapRemove
        )?,
        signature(
            meter,
            "keys",
            2,
            sequence![
                meter;
                map(meter, leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?)?
            ],
            unary(meter, leaf(meter, || Ty::Param(0))?, Ty::List)?,
            B::MapKeys
        )?,
        signature(
            meter,
            "values",
            2,
            sequence![
                meter;
                map(meter, leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?)?
            ],
            unary(meter, leaf(meter, || Ty::Param(1))?, Ty::List)?,
            B::MapValues
        )?,
        signature(
            meter,
            "first_entry",
            2,
            sequence![
                meter;
                map(meter, leaf(meter, || Ty::Param(0))?, leaf(meter, || Ty::Param(1))?)?
            ],
            nominal(
                meter,
                OPTION,
                sequence![
                    meter;
                    tuple(
                        meter,
                        sequence![
                            meter;
                            leaf(meter, || Ty::Param(0))?,
                            leaf(meter, || Ty::Param(1))?
                        ]
                    )?
                ],
                Ty::Enum
            )?,
            B::MapFirst
        )?
    ];
    Ok(())
}

fn sets<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "add",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Set)?,
                leaf(meter, || Ty::Param(0))?
            ],
            tuple(meter, sequence![meter; ])?,
            B::SetAdd
        )?,
        signature(
            meter,
            "remove",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Set)?,
                leaf(meter, || Ty::Param(0))?
            ],
            leaf(meter, || Ty::Bool)?,
            B::SetRemove
        )?,
        signature(
            meter,
            "len",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Set)?],
            leaf(meter, || Ty::Int)?,
            B::SetLen
        )?,
        signature(
            meter,
            "contains",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Set)?,
                leaf(meter, || Ty::Param(0))?
            ],
            leaf(meter, || Ty::Bool)?,
            B::SetContains
        )?,
        signature(
            meter,
            "union",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Set)?,
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Set)?
            ],
            unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Set)?,
            B::SetUnion
        )?,
        signature(
            meter,
            "intersect",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Set)?,
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Set)?
            ],
            unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Set)?,
            B::SetIntersect
        )?,
        signature(
            meter,
            "difference",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Set)?,
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Set)?
            ],
            unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Set)?,
            B::SetDifference
        )?
    ];
    Ok(())
}

fn deques<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "push_front",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Deque)?,
                leaf(meter, || Ty::Param(0))?
            ],
            tuple(meter, sequence![meter; ])?,
            B::DequePushFront
        )?,
        signature(
            meter,
            "push_back",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Deque)?,
                leaf(meter, || Ty::Param(0))?
            ],
            tuple(meter, sequence![meter; ])?,
            B::DequePushBack
        )?,
        signature(
            meter,
            "pop_front",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Deque)?],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?,
            B::DequePopFront
        )?,
        signature(
            meter,
            "pop_back",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Deque)?],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?,
            B::DequePopBack
        )?,
        signature(
            meter,
            "front",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Deque)?],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?,
            B::DequeFront
        )?,
        signature(
            meter,
            "back",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Deque)?],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?,
            B::DequeBack
        )?,
        signature(
            meter,
            "len",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Deque)?],
            leaf(meter, || Ty::Int)?,
            B::DequeLen
        )?
    ];
    Ok(())
}

fn heaps<M: WorldProducer>(
    meter: &M,
    signatures: &mut Vec<BuiltinSig>,
    capacity: &mut u64,
) -> Result<(), M::Error> {
    append_sequence![
        meter,
        signatures,
        capacity;
        signature(
            meter,
            "Heap",
            1,
            sequence![meter; ],
            unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Heap)?,
            B::HeapNew
        )?,
        signature(
            meter,
            "push",
            1,
            sequence![
                meter;
                unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Heap)?,
                leaf(meter, || Ty::Param(0))?
            ],
            tuple(meter, sequence![meter; ])?,
            B::HeapPush
        )?,
        signature(
            meter,
            "pop",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Heap)?],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?,
            B::HeapPop
        )?,
        signature(
            meter,
            "peek",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Heap)?],
            nominal(meter, OPTION, sequence![meter; leaf(meter, || Ty::Param(0))?], Ty::Enum)?,
            B::HeapPeek
        )?,
        signature(
            meter,
            "len",
            1,
            sequence![meter; unary(meter, leaf(meter, || Ty::Param(0))?, Ty::Heap)?],
            leaf(meter, || Ty::Int)?,
            B::HeapLen
        )?
    ];
    Ok(())
}
