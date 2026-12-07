use crate::check::traits::TraitSet;
use crate::check::types::{ModuleId, Ty};
use crate::check::world::materialize::{
    WorldProducer, leaf, record, text, text_record, tuple, unary,
};
use crate::check::world::storage::WorldStorage;
use crate::check::world::{EnumInfo, Sealed, StructInfo};
use crate::span::Span;

pub(in crate::check::world) fn nominals<M: WorldProducer>(
    meter: &M,
    storage: &mut WorldStorage,
) -> Result<(Vec<StructInfo>, Vec<EnumInfo>), M::Error> {
    let mut structs = sequence![
        meter,
        &mut storage.structs;
        range(meter)?,
        caps(meter)?,
        utf8_error(meter)?,
        fault(meter)?
    ];
    let capabilities = super::capabilities::structs(meter)?;
    meter.grow(&mut structs, &mut storage.structs, capabilities.len())?;
    structs.extend(capabilities);
    let mut enums = sequence![
        meter,
        &mut storage.enums;
        option(meter)?,
        result(meter)?,
        parse_error(meter)?,
        fs_error(meter)?,
        desc(meter)?,
        fault_kind(meter)?,
        super::capabilities::enforcer(meter)?
    ];
    let modules = super::capabilities::module_enums(meter)?;
    meter.grow(&mut enums, &mut storage.enums, modules.len())?;
    enums.extend(modules);
    meter.poll()?;
    Ok((structs, enums))
}

fn range<M: WorldProducer>(meter: &M) -> Result<StructInfo, M::Error> {
    record(meter, || {
        Ok(StructInfo {
            module: ModuleId(0),
            name: text(meter, "Range")?,
            name_span: Span::new(0, 0),
            docs: text(meter, "An Int range produced by `a..b` or `a..=b`.")?,
            generics: 0,
            generic_names: sequence![meter; ],
            bounds: sequence![meter; ],
            fields: sequence![
                meter;
                record(meter, || Ok((text(meter, "start")?, leaf(meter, || Ty::Int)?)))?,
                record(meter, || Ok((text(meter, "end")?, leaf(meter, || Ty::Int)?)))?,
                record(
                    meter,
                    || Ok((text(meter, "inclusive")?, leaf(meter, || Ty::Bool)?))
                )?
            ],
            public: true,
            opaque: false,
            resource: false,
            task_bound: false,
            generated: false,
            sealed: Sealed::NONE,
            close: None,
            span: Span::new(0, 0),
        })
    })
}

fn caps<M: WorldProducer>(meter: &M) -> Result<StructInfo, M::Error> {
    record(meter, || {
        Ok(StructInfo {
            module: ModuleId(0),
            name: text(meter, "Caps")?,
            name_span: Span::new(0, 0),
            docs: text(
                meter,
                "The root capability a launch hands to `fn main(caps: Caps)`.",
            )?,
            generics: 0,
            generic_names: sequence![meter; ],
            bounds: sequence![meter; ],
            fields: sequence![
                meter;
                record(
                    meter,
                    || Ok(
                        (
                            text(meter, "granted")?,
                            unary(meter, leaf(meter, || Ty::Str)?, Ty::List)?
                        )
                    )
                )?,
                record(
                    meter,
                    || Ok(
                        (
                            text(meter, "bounds")?,
                            unary(
                                meter,
                                tuple(
                                    meter,
                                    sequence![
                                        meter;
                                        leaf(meter, || Ty::Str)?,
                                        leaf(meter, || Ty::Str)?
                                    ]
                                )?,
                                Ty::List
                            )?
                        )
                    )
                )?
            ],
            public: true,
            opaque: true,
            resource: false,
            task_bound: false,
            generated: false,
            sealed: Sealed::NONE,
            close: None,
            span: Span::new(0, 0),
        })
    })
}

fn utf8_error<M: WorldProducer>(meter: &M) -> Result<StructInfo, M::Error> {
    record(meter, || {
        Ok(StructInfo {
            module: ModuleId(0),
            name: text(meter, "Utf8Error")?,
            name_span: Span::new(0, 0),
            docs: text(
                meter,
                "Why a `decode_utf8` did not work: `at` is the offset of the first byte that is not valid UTF-8.",
            )?,
            generics: 0,
            generic_names: sequence![meter; ],
            bounds: sequence![meter; ],
            fields: sequence![
                meter;
                record(meter, || Ok((text(meter, "at")?, leaf(meter, || Ty::Int)?)))?
            ],
            public: true,
            opaque: false,
            resource: false,
            task_bound: false,
            generated: false,
            sealed: Sealed::NONE,
            close: None,
            span: Span::new(0, 0),
        })
    })
}

fn fault<M: WorldProducer>(meter: &M) -> Result<StructInfo, M::Error> {
    record(meter, || {
        Ok(StructInfo {
            module: ModuleId(0),
            name: text(meter, "Fault")?,
            name_span: Span::new(0, 0),
            docs: text(
                meter,
                "What `supervise` returns for a body that panicked or hit a resource limit; its accessors are built in.",
            )?,
            generics: 0,
            generic_names: sequence![meter; ],
            bounds: sequence![meter; ],
            fields: sequence![meter; ],
            public: true,
            opaque: true,
            resource: false,
            task_bound: false,
            generated: false,
            sealed: Sealed::TRANSFER,
            close: None,
            span: Span::new(0, 0),
        })
    })
}

fn option<M: WorldProducer>(meter: &M) -> Result<EnumInfo, M::Error> {
    record(meter, || {
        Ok(EnumInfo {
            module: ModuleId(0),
            name: text(meter, "Option")?,
            name_span: Span::new(0, 0),
            docs: text(meter, "A value that may be absent. `Some(v)` or `None`.")?,
            generics: 1,
            generic_names: sequence![meter; text_record(meter, "T")?],
            bounds: sequence![meter; record(meter, || Ok(TraitSet::new()))?],
            span: Span::new(0, 0),
            variants: sequence![
                meter;
                record(
                    meter,
                    || Ok(
                        (
                            text(meter, "Some")?,
                            sequence![meter; leaf(meter, || Ty::Param(0))?]
                        )
                    )
                )?,
                record(meter, || Ok((text(meter, "None")?, sequence![meter; ])))?
            ],
            labels: sequence![meter; ],
            public: true,
            opaque: false,
        })
    })
}

fn result<M: WorldProducer>(meter: &M) -> Result<EnumInfo, M::Error> {
    record(meter, || {
        Ok(EnumInfo {
            module: ModuleId(0),
            name: text(meter, "Result")?,
            name_span: Span::new(0, 0),
            docs: text(meter, "A value or a failure. `Ok(v)` or `Err(e)`.")?,
            generics: 2,
            generic_names: sequence![
                meter;
                text_record(meter, "T")?,
                text_record(meter, "E")?
            ],
            bounds: sequence![
                meter;
                record(meter, || Ok(TraitSet::new()))?,
                record(meter, || Ok(TraitSet::new()))?
            ],
            span: Span::new(0, 0),
            variants: sequence![
                meter;
                record(
                    meter,
                    || Ok(
                        (
                            text(meter, "Ok")?,
                            sequence![meter; leaf(meter, || Ty::Param(0))?]
                        )
                    )
                )?,
                record(
                    meter,
                    || Ok(
                        (
                            text(meter, "Err")?,
                            sequence![meter; leaf(meter, || Ty::Param(1))?]
                        )
                    )
                )?
            ],
            labels: sequence![meter; ],
            public: true,
            opaque: false,
        })
    })
}

fn parse_error<M: WorldProducer>(meter: &M) -> Result<EnumInfo, M::Error> {
    record(meter, || {
        Ok(EnumInfo {
            module: ModuleId(0),
            name: text(meter, "ParseError")?,
            name_span: Span::new(0, 0),
            docs: text(meter, "Why a `parse_int` or `parse_float` did not work.")?,
            generics: 0,
            generic_names: sequence![meter; ],
            bounds: sequence![meter; ],
            span: Span::new(0, 0),
            variants: sequence![
                meter;
                record(
                    meter,
                    || Ok(
                        (
                            text(meter, "Invalid")?,
                            sequence![meter; leaf(meter, || Ty::Str)?]
                        )
                    )
                )?
            ],
            labels: sequence![meter; ],
            public: true,
            opaque: false,
        })
    })
}

fn fault_kind<M: WorldProducer>(meter: &M) -> Result<EnumInfo, M::Error> {
    record(meter, || {
        Ok(EnumInfo {
            module: ModuleId(0),
            name: text(meter, "FaultKind")?,
            name_span: Span::new(0, 0),
            docs: text(meter, "Why a supervised body ended.")?,
            generics: 0,
            generic_names: sequence![meter; ],
            bounds: sequence![meter; ],
            span: Span::new(0, 0),
            variants: sequence![
                meter;
                record(meter, || Ok((text(meter, "Panic")?, sequence![meter; ])))?,
                record(meter, || Ok((text(meter, "ResourceLimit")?, sequence![meter; ])))?,
                record(meter, || Ok((text(meter, "ComponentTrap")?, sequence![meter; ])))?
            ],
            labels: sequence![meter; ],
            public: true,
            opaque: false,
        })
    })
}

fn fs_error<M: WorldProducer>(meter: &M) -> Result<EnumInfo, M::Error> {
    record(meter, || {
        Ok(EnumInfo {
            module: ModuleId(1),
            name: text(meter, "Error")?,
            name_span: Span::new(0, 0),
            docs: text(meter, "Why a filesystem call did not work.")?,
            generics: 0,
            generic_names: sequence![meter; ],
            bounds: sequence![meter; ],
            span: Span::new(0, 0),
            variants: sequence![
                meter;
                record(
                    meter,
                    || Ok(
                        (
                            text(meter, "NotFound")?,
                            sequence![meter; leaf(meter, || Ty::Str)?]
                        )
                    )
                )?,
                record(
                    meter,
                    || Ok(
                        (
                            text(meter, "PermissionDenied")?,
                            sequence![meter; leaf(meter, || Ty::Str)?]
                        )
                    )
                )?,
                record(
                    meter,
                    || Ok(
                        (text(meter, "Other")?, sequence![meter; leaf(meter, || Ty::Str)?])
                    )
                )?,
                super::capabilities::denied_variant(meter)?,
                record(
                    meter,
                    || Ok(
                        (
                            text(meter, "Unsupported")?,
                            sequence![meter; leaf(meter, || Ty::Str)?]
                        )
                    )
                )?
            ],
            labels: sequence![meter; ],
            public: true,
            opaque: false,
        })
    })
}

fn desc<M: WorldProducer>(meter: &M) -> Result<EnumInfo, M::Error> {
    record(meter, || {
        Ok(EnumInfo {
            module: ModuleId(0),
            name: text(meter, "Desc")?,
            name_span: Span::new(0, 0),
            docs: text(meter, "An ordering key whose derived order is reversed.")?,
            generics: 1,
            generic_names: sequence![meter; text_record(meter, "T")?],
            bounds: sequence![meter; record(meter, || Ok(TraitSet::new()))?],
            span: Span::new(0, 0),
            variants: sequence![
                meter;
                record(
                    meter,
                    || Ok(
                        (
                            text(meter, "Desc")?,
                            sequence![meter; leaf(meter, || Ty::Param(0))?]
                        )
                    )
                )?
            ],
            labels: sequence![meter; ],
            public: true,
            opaque: false,
        })
    })
}
