use std::collections::HashMap;

use crate::check::types::materialize::{Controlled, Materializer, Ordinary, Producer};
use crate::check::types::{Row, Ty};
use crate::check::world::BuiltinSig;
use crate::check::world::builtins::Builtin;

pub(in crate::check::world) trait BootstrapProducer: Producer {
    fn box_ty(&self, value: Ty) -> Result<Box<Ty>, Self::Error>;
}

impl BootstrapProducer for Controlled<'_> {
    fn box_ty(&self, value: Ty) -> Result<Box<Ty>, Self::Error> {
        self.prepay_retirement(1)?;
        self.slot()?;
        let reservation = crate::compiler_control::allocation::prepare_box(self.0)?;
        Ok(reservation.write(value))
    }
}

impl BootstrapProducer for Ordinary {
    fn box_ty(&self, value: Ty) -> Result<Box<Ty>, Self::Error> {
        self.prepay_retirement(1)?;
        self.slot()?;
        Ok(Box::write(Box::<Ty>::new_uninit(), value))
    }
}

pub(in crate::check::world) fn vector<M: Producer, T>(meter: &M) -> Result<Vec<T>, M::Error> {
    meter.nodes(1)?;
    meter.prepay_retirement(1)?;
    Ok(Vec::new())
}

pub(in crate::check::world) fn dictionary<M: Producer, K, V>(
    meter: &M,
) -> Result<HashMap<K, V>, M::Error> {
    meter.nodes(1)?;
    meter.prepay_retirement(1)?;
    Ok(HashMap::new())
}

pub(in crate::check::world) fn set<M: Producer, T>(
    meter: &M,
) -> Result<std::collections::HashSet<T>, M::Error> {
    meter.nodes(1)?;
    meter.prepay_retirement(1)?;
    Ok(std::collections::HashSet::new())
}

pub(in crate::check::world) fn text_record<M: Producer>(
    meter: &M,
    value: &str,
) -> Result<String, M::Error> {
    meter.work(1)?;
    meter.nodes(1)?;
    text(meter, value)
}

pub(in crate::check::world) fn text<M: Producer>(
    meter: &M,
    text: &str,
) -> Result<String, M::Error> {
    meter.prepay_retirement(1)?;
    let mut owned = String::new();
    meter.append(&mut owned, &mut 0, text)?;
    Ok(owned)
}

pub(in crate::check::world) fn leaf<M: Producer>(
    meter: &M,
    make: impl FnOnce() -> Ty,
) -> Result<Ty, M::Error> {
    record(meter, || Ok(make()))
}

pub(in crate::check::world) fn unary<M: BootstrapProducer>(
    meter: &M,
    child: Ty,
    make: impl FnOnce(Box<Ty>) -> Ty,
) -> Result<Ty, M::Error> {
    record(meter, || Ok(make(meter.box_ty(child)?)))
}

pub(in crate::check::world) fn map<M: BootstrapProducer>(
    meter: &M,
    key: Ty,
    value: Ty,
) -> Result<Ty, M::Error> {
    record(meter, || {
        let key = meter.box_ty(key)?;
        Ok(Ty::Map(key, meter.box_ty(value)?))
    })
}

pub(in crate::check::world) fn function<M: BootstrapProducer>(
    meter: &M,
    params: Vec<Ty>,
    return_type: Ty,
    row: Row,
) -> Result<Ty, M::Error> {
    meter.work(row.work())?;
    if row.retirement_work() != 0 {
        meter.nodes(1)?;
        meter.prepay_retirement(row.retirement_work())?;
    }
    record(meter, || {
        Ok(Ty::Fn(params, meter.box_ty(return_type)?, row))
    })
}

pub(in crate::check::world) fn tuple<M: Producer>(
    meter: &M,
    children: Vec<Ty>,
) -> Result<Ty, M::Error> {
    record(meter, || Ok(Ty::Tuple(children)))
}

pub(in crate::check::world) fn nominal<M: Producer, Id>(
    meter: &M,
    id: Id,
    children: Vec<Ty>,
    make: impl FnOnce(Id, Vec<Ty>) -> Ty,
) -> Result<Ty, M::Error> {
    record(meter, || Ok(make(id, children)))
}

pub(in crate::check::world) fn signature<M: Producer>(
    meter: &M,
    name: &'static str,
    generics: u32,
    params: Vec<Ty>,
    return_type: Ty,
    kind: Builtin,
) -> Result<BuiltinSig, M::Error> {
    record(meter, || {
        Ok(BuiltinSig {
            name,
            generics,
            params,
            return_type,
            kind,
            first_inout: crate::check::world::builtin_first_inout(kind),
            first_read: crate::check::world::builtin_first_read(kind),
        })
    })
}

pub(in crate::check::world) fn record<M: Producer, T>(
    meter: &M,
    make: impl FnOnce() -> Result<T, M::Error>,
) -> Result<T, M::Error> {
    meter.work(1)?;
    meter.nodes(1)?;
    meter.prepay_retirement(1)?;
    make()
}

pub(in crate::check::world) fn prepare_ty_drop<M: Materializer>(
    ty: &Ty,
    meter: &M,
) -> Result<(), M::Error> {
    let containers = match ty {
        Ty::Tuple(_)
        | Ty::Struct(_, _)
        | Ty::Enum(_, _)
        | Ty::List(_)
        | Ty::Set(_)
        | Ty::Deque(_)
        | Ty::Heap(_)
        | Ty::Task(_)
        | Ty::Chan(_) => 1,
        Ty::Map(_, _) => 2,
        Ty::Fn(_, _, row) => 2 + row.retirement_work(),
        _ => 0,
    };
    meter.work(1 + containers)?;
    for child in ty.children() {
        prepare_ty_drop(child, meter)?;
    }
    Ok(())
}
