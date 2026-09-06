use super::*;
use crate::check::types::materialize::Ordinary;

#[test]
fn resource_shapes_use_copy_bounds_without_erasing_fixed_resources() {
    let mut world = World::new();
    world.structs[world.range.0 as usize].is_resource = true;
    world.refresh_resource_shapes_with(&Ordinary).unwrap();
    let resource = Ty::Struct(world.range, Vec::new());
    let copy = [traits::close([Trait::Copy])];
    let data = [traits::close([Trait::Data])];
    for ty in [
        Ty::Param(0),
        Ty::List(Box::new(Ty::Param(0))),
        Ty::Enum(world.option, vec![Ty::Param(0)]),
        Ty::Tuple(vec![Ty::Param(0), Ty::Int]),
    ] {
        assert!(world.holds_resource(&ty));
        assert!(!world.holds_resource_with_bounds(&ty, &copy));
        assert!(!world.holds_resource_with_bounds(&ty, &data));
        let mixed = Ty::Tuple(vec![ty, resource.clone()]);
        assert!(world.holds_resource_with_bounds(&mixed, &copy));
        assert!(world.holds_resource_with_bounds(&mixed, &data));
    }
    assert!(world.holds_resource_with_bounds(&Ty::Param(1), &copy));
    assert!(world.holds_resource_with_bounds(&resource, &copy));
    assert!(!world.holds_resource_with_bounds(&Ty::Int, &[]));
}

#[test]
fn overlap_matches_ground_instantiation_for_small_signatures() {
    let t = || Ty::Param(0);
    let list = |ty| Ty::List(Box::new(ty));
    let signatures = vec![
        Ty::Int,
        Ty::Bool,
        t(),
        list(t()),
        list(Ty::Int),
        list(Ty::Bool),
        Ty::Tuple(vec![t(), t()]),
        Ty::Tuple(vec![t(), Ty::Int]),
        Ty::Tuple(vec![Ty::Int, t()]),
        Ty::Tuple(vec![list(t()), t()]),
        Ty::Tuple(vec![t(), list(t())]),
        Ty::Fn(vec![t()], Box::new(t())),
        Ty::Fn(vec![Ty::Int], Box::new(Ty::Bool)),
        Ty::Heap(Box::new(t())),
        Ty::Heap(Box::new(Ty::Int)),
        Ty::Map(Box::new(t()), Box::new(t())),
    ];
    let seeds = [Ty::Int, Ty::Bool, list(Ty::Int), list(Ty::Bool)];
    let domain: Vec<_> = signatures
        .iter()
        .flat_map(|ty| {
            seeds
                .iter()
                .map(|arg| ty.instantiate(std::slice::from_ref(arg)))
        })
        .collect();
    let instances: Vec<Vec<Ty>> = signatures
        .iter()
        .map(|ty| {
            domain
                .iter()
                .map(|arg| ty.instantiate(std::slice::from_ref(arg)))
                .collect()
        })
        .collect();
    for (i, left) in signatures.iter().enumerate() {
        for (j, right) in signatures.iter().enumerate() {
            let expected = instances[i].iter().any(|ty| instances[j].contains(ty));
            assert_eq!(overlaps(left, right), expected, "{left:?} / {right:?}");
        }
    }
}

#[test]
fn multivariable_overlap_matches_independent_ground_assignments() {
    fn shape(kind: u8, mut parts: Vec<Ty>) -> Ty {
        match kind {
            0 => Ty::Tuple(parts),
            1 => {
                let ret = parts.pop().unwrap();
                Ty::Fn(parts, Box::new(ret))
            }
            2 => {
                let key = parts.remove(0);
                Ty::Map(Box::new(key), Box::new(Ty::Tuple(parts)))
            }
            3 => Ty::Heap(Box::new(Ty::Tuple(parts))),
            4 => Ty::List(Box::new(Ty::Tuple(parts))),
            5 | 6 => Ty::Struct(StructId(u32::from(kind - 5)), parts),
            7 | 8 => Ty::Enum(EnumId(u32::from(kind - 7)), parts),
            _ => unreachable!("one of the enumerated constructors"),
        }
    }

    let mut signatures = Vec::new();
    for kind in 0..9 {
        for layout in 0..64 {
            let leaves: [u8; 3] = std::array::from_fn(|index| (layout >> (index * 2)) & 3);
            let parts = leaves
                .iter()
                .map(|leaf| match leaf {
                    0 | 1 => Ty::Param(u32::from(*leaf)),
                    2 => Ty::Int,
                    3 => Ty::Bool,
                    _ => unreachable!("two parameters or two ground atoms"),
                })
                .collect();
            let mut ground = 0u8;
            // Fixed constructors make these two ground atoms a complete witness domain.
            for assignment in 0..4 {
                let mut instance = 0;
                for (position, leaf) in leaves.iter().enumerate() {
                    let atom = match leaf {
                        0 | 1 => (assignment >> leaf) & 1,
                        2 => 0,
                        3 => 1,
                        _ => unreachable!("a leaf from the signature"),
                    };
                    instance |= atom << position;
                }
                ground |= 1 << instance;
            }
            signatures.push((kind, ground, shape(kind, parts)));
        }
    }

    for (left_kind, left_ground, left) in &signatures {
        for (right_kind, right_ground, right) in &signatures {
            let expected = left_kind == right_kind && left_ground & right_ground != 0;
            assert_eq!(overlaps(left, right), expected, "{left:?} / {right:?}");
        }
    }
}

#[test]
fn overload_parameters_require_finite_consistent_bindings() {
    assert!(!overlaps(
        &Ty::Tuple(vec![Ty::Param(0), Ty::List(Box::new(Ty::Param(0)))]),
        &Ty::Tuple(vec![Ty::List(Box::new(Ty::Param(0))), Ty::Param(0)]),
    ));
    assert!(overlaps(
        &Ty::Heap(Box::new(Ty::Param(0))),
        &Ty::Heap(Box::new(Ty::Int)),
    ));
    let mut left = Vec::new();
    let mut right = Vec::new();
    for index in 0..2_048 {
        left.extend([Ty::Param(index), Ty::Param(index + 1)]);
        right.extend([Ty::Param(index), Ty::Param(index)]);
    }
    left.extend([Ty::Param(0), Ty::Param(0)]);
    right.extend([Ty::Int, Ty::Str]);
    assert!(!overlaps(&Ty::Tuple(left), &Ty::Tuple(right)));
}

#[test]
fn signature_walks_fit_an_ordinary_stack() {
    std::thread::spawn(|| {
        let world = World::new();
        let mut module = ast::Module::default();
        module.types.push(ast::TypeRef {
            kind: ast::TypeRefKind::Tuple(Vec::new()),
            span: Span::new(0, 0),
        });
        for index in 0..20_000 {
            module.types.push(ast::TypeRef {
                kind: ast::TypeRefKind::Optional(ast::TypeId(index)),
                span: Span::new(0, 0),
            });
        }
        let mut diagnostics = Vec::new();
        let lowered = world.lower_type(
            ModuleId(0),
            &module,
            &[],
            &[],
            ast::TypeId(20_000),
            &mut diagnostics,
        );
        assert!(diagnostics.is_empty());
        let mut count = 0;
        let mut here = &lowered;
        while let Ty::Enum(id, args) = here {
            assert_eq!(*id, world.option);
            here = &args[0];
            count += 1;
        }
        assert_eq!(count, 20_000);
        assert!(here.is_unit());

        let mut first = Ty::Struct(world.range, Vec::new());
        let mut second = Ty::Int;
        for _ in 0..8_192 {
            first = Ty::List(Box::new(first));
            second = Ty::List(Box::new(second));
        }
        let mut hidden = Vec::new();
        let range = &world.structs[world.range.0 as usize];
        world.private_types_in(range.module, &first, &mut hidden);
        assert_eq!(hidden.is_empty(), range.is_pub);
        assert!(!overlaps(&first, &second));
        assert!(overlaps(&first, &first));
    })
    .join()
    .expect("signature traversal uses heap continuations");
}

#[test]
fn type_lowering_keeps_parent_and_child_diagnostic_order() {
    let mut module = ast::Module::default();
    for (index, text) in ["MissingA", "MissingB", "MissingC"].into_iter().enumerate() {
        let span = Span::new(index as u32, index as u32 + 1);
        module.types.push(ast::TypeRef {
            kind: ast::TypeRefKind::Path {
                segments: vec![ast::Name {
                    text: text.into(),
                    span,
                }],
                args: Vec::new(),
            },
            span,
        });
    }
    for (params, ret, start) in [
        (vec![ast::TypeId(0)], Some(ast::TypeId(1)), 3),
        (vec![ast::TypeId(3)], Some(ast::TypeId(2)), 4),
    ] {
        let span = Span::new(start, start + 1);
        module.types.push(ast::TypeRef {
            kind: ast::TypeRefKind::Fn {
                params,
                ret,
                uses: Some(ast::UsesClause {
                    effects: Vec::new(),
                    span,
                }),
            },
            span,
        });
    }
    let mut diagnostics = Vec::new();
    let ty = World::new().lower_type(
        ModuleId(0),
        &module,
        &[],
        &[],
        ast::TypeId(4),
        &mut diagnostics,
    );
    assert_eq!(
        ty,
        Ty::Fn(
            vec![Ty::Fn(vec![Ty::Error], Box::new(Ty::Error))],
            Box::new(Ty::Error)
        )
    );
    let found: Vec<_> = diagnostics.iter().map(|d| (d.code, d.span.start)).collect();
    assert_eq!(
        found,
        [
            ("effect-in-type", 4),
            ("effect-in-type", 3),
            ("unknown-type", 0),
            ("unknown-type", 1),
            ("unknown-type", 2),
        ]
    );
}

#[test]
fn private_signature_types_keep_first_mention_order_in_all_containers() {
    let mut world = World::new();
    world.structs[world.range.0 as usize].is_pub = false;
    let range = &world.structs[world.range.0 as usize];
    let module = range.module;
    let range_name = range.name.clone();
    world.enums[world.option.0 as usize].module = module;
    world.enums[world.option.0 as usize].is_pub = false;
    let option_name = world.enums[world.option.0 as usize].name.clone();
    let ty = Ty::Fn(
        vec![Ty::Task(Box::new(Ty::Struct(world.range, Vec::new())))],
        Box::new(Ty::Chan(Box::new(Ty::Enum(
            world.option,
            vec![Ty::Struct(world.range, Vec::new())],
        )))),
    );
    let mut hidden = Vec::new();
    world.private_types_in(module, &ty, &mut hidden);
    assert_eq!(hidden, [range_name, option_name]);
}

#[test]
fn deeply_nested_linear_shapes_fit_a_small_host_stack() {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let mut world = World::new();
            world.structs[world.range.0 as usize].is_resource = true;
            world.refresh_resource_shapes_with(&Ordinary).unwrap();
            let resource = Ty::Struct(world.range, Vec::new());

            let mut wrapped = resource.clone();
            for _ in 0..100_000 {
                wrapped = Ty::Enum(world.option, vec![wrapped]);
            }
            assert!(world.holds_resource(&wrapped));

            let mut buried = resource;
            for _ in 0..100_000 {
                buried = Ty::List(Box::new(buried));
            }
            assert!(world.holds_resource(&buried));
        })
        .expect("small-stack resource worker starts")
        .join()
        .expect("resource shape checks stay off the host stack");
}
