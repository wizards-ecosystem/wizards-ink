use super::*;

pub(in crate::check::world) fn record<M: Materializer, T>(
    meter: &M,
    make: impl FnOnce() -> Result<T, M::Error>,
) -> Result<T, M::Error> {
    meter.work(1)?;
    meter.nodes(1)?;
    make()
}

pub(in crate::check::world) fn vector<M: Materializer, T>(meter: &M) -> Result<Vec<T>, M::Error> {
    meter.nodes(1)?;
    Ok(Vec::new())
}

pub(in crate::check::world) fn dictionary<M: Materializer, K, V>(
    meter: &M,
) -> Result<HashMap<K, V>, M::Error> {
    meter.nodes(1)?;
    Ok(HashMap::new())
}

pub(in crate::check::world) fn text<M: Materializer>(
    meter: &M,
    text: &str,
) -> Result<String, M::Error> {
    let mut result = String::new();
    meter.append(&mut result, &mut 0, text)?;
    Ok(result)
}

pub(in crate::check::world) fn leaf<M: Materializer>(
    meter: &M,
    make: impl FnOnce() -> Ty,
) -> Result<Ty, M::Error> {
    record(meter, || Ok(make()))
}

pub(in crate::check::world) fn unary<M: Materializer>(
    meter: &M,
    child: Ty,
    make: impl FnOnce(Box<Ty>) -> Ty,
) -> Result<Ty, M::Error> {
    record(meter, || Ok(make(meter.boxed(child)?)))
}

pub(in crate::check::world) fn map<M: Materializer>(
    meter: &M,
    key: Ty,
    value: Ty,
) -> Result<Ty, M::Error> {
    record(meter, || {
        Ok(Ty::Map(meter.boxed(key)?, meter.boxed(value)?))
    })
}

pub(in crate::check::world) fn tuple<M: Materializer>(
    meter: &M,
    children: Vec<Ty>,
) -> Result<Ty, M::Error> {
    record(meter, || Ok(Ty::Tuple(children)))
}

pub(in crate::check::world) fn nominal<M: Materializer, Id>(
    meter: &M,
    id: Id,
    children: Vec<Ty>,
    make: impl FnOnce(Id, Vec<Ty>) -> Ty,
) -> Result<Ty, M::Error> {
    record(meter, || Ok(make(id, children)))
}

pub(in crate::check::world) fn signature<M: Materializer>(
    meter: &M,
    name: &'static str,
    generics: u32,
    params: Vec<Ty>,
    ret: Ty,
    kind: Builtin,
    first_inout: bool,
) -> Result<BuiltinSig, M::Error> {
    record(meter, || {
        Ok(BuiltinSig {
            name,
            generics,
            params,
            ret,
            kind,
            first_inout,
        })
    })
}
