use crate::compiler_control::materialize::doubles::sampled_stops;
use super::*;

use crate::check::definitions::components;

fn keys_with_structs(structs: Vec<std::sync::Arc<identity::Identity>>) -> identity::DefinitionKeys {
    identity::DefinitionKeys {
        modules: Vec::new(),
        functions: Vec::new(),
        constants: Vec::new(),
        tests: Vec::new(),
        structs,
        enums: Vec::new(),
        interfaces: Vec::new(),
        conformances: Vec::new(),
        effects: Vec::new(),
    }
}

#[test]
fn resolved_outline_catalog_covers_existing_definition_kinds() {
    use identity::SourceModule;
    use outline::Catalog;
    let budget = CompilerControl::new(CompilerProfile::default());
    for source in SOURCES {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", (*source).to_owned()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let sources = modules
            .iter()
            .map(|module| SourceModule {
                ast: module.ast(),
                text: &module.source,
            })
            .collect::<Vec<_>>();
        let catalog =
            Catalog::new_in(&budget, checked.world(), &sources, &checked.const_tys).unwrap();
        let coordinates =
            components::Coordinates::new_in(&budget, checked.world(), &catalog.keys, &sources)
                .unwrap();
        for module in &coordinates.modules {
            for (index, node) in module.expressions.iter().enumerate() {
                assert_eq!(
                    module
                        .expression(&budget, node.owner, node.span, node.ordinal)
                        .unwrap(),
                    Some(crate::ast::ExprId(index as u32))
                );
            }
            for (index, node) in module.patterns.iter().enumerate() {
                assert_eq!(
                    module
                        .pattern(&budget, node.owner, node.span, node.ordinal)
                        .unwrap(),
                    Some(crate::ast::PatId(index as u32))
                );
            }
        }

        for keys in [
            &catalog.keys.functions,
            &catalog.keys.constants,
            &catalog.keys.structs,
            &catalog.keys.enums,
            &catalog.keys.interfaces,
            &catalog.keys.conformances,
        ] {
            for (index, key) in keys.iter().enumerate() {
                let found = catalog
                    .find(&budget, key)
                    .unwrap()
                    .expect("unique fixture declaration");
                assert_eq!(found.index as usize, index);
                assert!(found.outline.same(&budget, &found.outline).unwrap());
            }
        }
    }
}

#[test]
fn resolved_outlines_ignore_implementation_edits_and_follow_reordered_declarations() {
    fn sources(modules: &[project::ModuleData]) -> Vec<SourceModule<'_>> {
        modules
            .iter()
            .map(|module| SourceModule {
                ast: module.ast(),
                text: &module.source,
            })
            .collect::<Vec<_>>()
    }
    use identity::{DefinitionKeys, SourceModule};
    use outline::Outline;
    let build = |source: &str| {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(!checked.module_tables().iter().any(|table| {
            table
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.severity == crate::diagnostics::Severity::Error)
        }));
        (modules, checked)
    };
    let (left_modules, left) = build(
        "struct Unused { n: Int }\nstruct Item { n: Int }\nfn value(x: Item) -> Int { x.n }\nfn main() {}\n",
    );
    let (right_modules, right) = build(
        "struct Item { n: Int }\nstruct Unused { n: Int }\nfn value(x: Item) -> Int { x.n + 1 }\nfn main() {}\n",
    );
    let budget = CompilerControl::new(CompilerProfile::default());
    let left_sources = sources(&left_modules);
    let right_sources = sources(&right_modules);
    let left_keys = DefinitionKeys::new_in(&budget, left.world(), &left_sources).unwrap();
    let right_keys = DefinitionKeys::new_in(&budget, right.world(), &right_sources).unwrap();
    let left_fn = left
        .world()
        .fns
        .iter()
        .position(|info| info.name == "value")
        .unwrap();
    let right_fn = right
        .world()
        .fns
        .iter()
        .position(|info| info.name == "value")
        .unwrap();
    assert!(
        left_keys.functions[left_fn]
            .same(&budget, &right_keys.functions[right_fn])
            .unwrap()
    );
    let left_outline =
        Outline::function(&budget, left.world(), &left_keys, &left_sources, left_fn).unwrap();
    let right_outline = Outline::function(
        &budget,
        right.world(),
        &right_keys,
        &right_sources,
        right_fn,
    )
    .unwrap();
    assert!(left_outline.same(&budget, &right_outline).unwrap());
    let left_struct = left
        .world()
        .structs
        .iter()
        .position(|info| info.name == "Item")
        .unwrap();
    let right_struct = right
        .world()
        .structs
        .iter()
        .position(|info| info.name == "Item")
        .unwrap();
    assert!(
        Outline::structure(&budget, left.world(), &left_keys, left_struct)
            .unwrap()
            .same(
                &budget,
                &Outline::structure(&budget, right.world(), &right_keys, right_struct).unwrap()
            )
            .unwrap()
    );
}

#[test]
fn semantic_outlines_compare_nominal_identity_instead_of_dense_ids() {
    use crate::check::types::{StructId, Ty};
    use identity::{Identity, Kind};
    use outline::Outline;
    let budget = CompilerControl::new(CompilerProfile::default());
    let left_key = Identity::new_in(&budget, Kind::Struct, "model", "Record", "", "").unwrap();
    let other_key = Identity::new_in(&budget, Kind::Struct, "model", "Other", "", "").unwrap();
    let right_key = Identity::new_in(&budget, Kind::Struct, "model", "Record", "", "").unwrap();
    let mut left = Outline::new(&budget).unwrap();
    left.ty(
        &budget,
        &crate::check::world::World::new(),
        &Ty::List(Box::new(Ty::Struct(StructId(0), vec![Ty::Int]))),
        &keys_with_structs(vec![left_key]),
    )
    .unwrap();
    let mut right = Outline::new(&budget).unwrap();
    right
        .ty(
            &budget,
            &crate::check::world::World::new(),
            &Ty::List(Box::new(Ty::Struct(StructId(1), vec![Ty::Int]))),
            &keys_with_structs(vec![other_key, right_key]),
        )
        .unwrap();
    assert!(left.same(&budget, &right).unwrap());
    right.text(&budget, "added default").unwrap();
    assert!(!left.same(&budget, &right).unwrap());
}

#[test]
fn a_function_types_row_is_part_of_its_outline() {
    use crate::check::types::{EffectRow, Row, Ty};
    use outline::Outline;
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut world = crate::check::world::World::new();
    let io = world.effects.declare("io");
    let outline_of = |row: Row| {
        let mut outline = Outline::new(&budget).unwrap();
        outline
            .ty(
                &budget,
                &world,
                &Ty::Fn(Vec::new(), Box::new(Ty::unit()), row),
                &keys_with_structs(Vec::new()),
            )
            .unwrap();
        outline
    };
    let free = outline_of(Row::free());
    let uses = outline_of(Row::Uses(EffectRow::of(&[io])));
    assert!(free.same(&budget, &outline_of(Row::free())).unwrap());
    assert!(!free.same(&budget, &uses).unwrap());
    assert!(!free.same(&budget, &outline_of(Row::Forwarded)).unwrap());
}

#[test]
fn semantic_outline_growth_stops_before_every_unadmitted_owner() {
    use crate::check::transaction::retire;
    use crate::check::types::{StructId, Ty};
    use identity::{Identity, Kind};
    use outline::Outline;
    let control = CompilerControl::new(CompilerProfile::default());
    let keys = keys_with_structs(vec![
        Identity::new_in(&control, Kind::Struct, "model", "Record", "", "").unwrap(),
    ]);
    let ty = Ty::Tuple(vec![
        Ty::Struct(StructId(0), vec![Ty::Int]),
        Ty::List(Box::new(Ty::Str)),
    ]);
    let exercise = |budget: &dyn Budget| {
        let mut outline = Outline::new(budget)?;
        let outcome = (|| {
            outline.ty(budget, &crate::check::world::World::new(), &ty, &keys)?;
            outline.text(budget, "parameter default")?;
            outline.scalar(budget, 3)?;
            Ok(())
        })();
        retire::finish(budget, outline, outcome)
    };
    let trace = Stops::new(None);
    exercise(&trace).unwrap();
    for (admission, index) in sampled_stops(trace.admissions.get())
        .map(|index| (true, index))
        .chain(sampled_stops(trace.polls.get()).map(|index| (false, index)))
    {
        for kind in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = Stops::new(Some((admission, index, kind)));
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&budget)));
            match (kind, result) {
                (InjectedStop::Error, Ok(Err(CompilerError::Invalidated)))
                | (InjectedStop::Cancel, Ok(Err(CompilerError::Cancelled)))
                | (InjectedStop::Panic, Err(_)) => {}
                _ => panic!("unexpected outline outcome at admission={admission}, index={index}"),
            }
            assert_eq!(budget.control.usage(), budget.stopped.get().unwrap());
        }
    }
}
