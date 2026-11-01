use crate::check::traits::TraitSet;
use crate::check::types::{ModuleId, Ty};
use crate::check::world::storage::WorldStorage;
use crate::check::world::{EnumInfo, StructInfo};
use crate::span::Span;

use crate::check::world::materialize::{WorldProducer, leaf, record, text, text_record, unary};

pub(super) fn nominals<M: WorldProducer>(
    meter: &M,
    storage: &mut WorldStorage,
) -> Result<(Vec<StructInfo>, Vec<EnumInfo>), M::Error> {
    let structs = sequence![
        meter,
        &mut storage.structs;
        record(
            meter,
            || Ok(
                StructInfo {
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
                    close: None,
                    span: Span::new(0, 0)
                }
            )
        )?,
        record(
            meter,
            || Ok(
                StructInfo {
                    module: ModuleId(0),
                    name: text(meter, "Caps")?,
                    name_span: Span::new(0, 0),
                    docs: text(
                        meter,
                        "The root capability a launch hands to `fn main(caps: Caps)`."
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
                        )?
                    ],
                    public: true,
                    opaque: true,
                    resource: false,
                    close: None,
                    span: Span::new(0, 0)
                }
            )
        )?,
        record(
            meter,
            || Ok(
                StructInfo {
                    module: ModuleId(0),
                    name: text(meter, "Utf8Error")?,
                    name_span: Span::new(0, 0),
                    docs: text(
                        meter,
                        "Why a `decode_utf8` did not work: `at` is the offset of the first byte that is not valid UTF-8."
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
                    close: None,
                    span: Span::new(0, 0)
                }
            )
        )?
    ];
    let enums = sequence![
        meter,
        &mut storage.enums;
        record(
            meter,
            || Ok(
                EnumInfo {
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
                    opaque: false
                }
            )
        )?,
        record(
            meter,
            || Ok(
                EnumInfo {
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
                    opaque: false
                }
            )
        )?,
        record(
            meter,
            || Ok(
                EnumInfo {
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
                    opaque: false
                }
            )
        )?,
        record(
            meter,
            || Ok(
                EnumInfo {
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
                        )?
                    ],
                    labels: sequence![meter; ],
                    public: true,
                    opaque: false
                }
            )
        )?,
        record(
            meter,
            || Ok(
                EnumInfo {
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
                    opaque: false
                }
            )
        )?
    ];
    meter.poll()?;
    Ok((structs, enums))
}
