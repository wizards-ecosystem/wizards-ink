use super::*;

#[test]
fn fresh_terminal_projections_transfer_their_result_without_a_retain() {
    let modules = project::with_prelude(vec![project::analyze_source(
            "main",
            "main.wzi",
            include_str!("../../../../tests/fixtures/embedded/programs/memory/an_abandoned_owner_moves_into_its_cleanup-01.wzi").to_string(),
        ).unwrap()]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();
    let site = Site {
        module: program.bodies[0].module,
        span: program.bodies[0].span,
    };
    let base = vm.regs.len();
    vm.regs.extend([
        Slot::Int(7),
        Slot::Int(8),
        Slot::Int(0),
        Slot::Int(9),
        Slot::Direct(Value::Struct {
            id: checked.world.range,
            fields: Heap::new(vec![Value::Int(0), Value::Int(1), Value::Bool(false)]),
        }),
    ]);
    let mut map = WzMap::default();
    map.insert(MapKey::of(&Value::Int(7)).unwrap(), Value::Int(42));
    let map = Value::Map(Heap::new(map));
    for (key, variant) in [(0, 0), (1, 1)] {
        crate::memory::reset_runtime_counters();
        let result = vm
            .project_ref(&map, &[Proj::Key(key)], base, site, false)
            .unwrap();
        assert_eq!(crate::memory::runtime_counters().retains, 0);
        assert!(matches!(result, Value::Enum { variant: actual, .. } if actual == variant));
    }
    assert!(
        matches!(&map, Value::Map(map) if matches!(map.get(&MapKey::of(&Value::Int(7)).unwrap()), Some(Value::Int(42))))
    );

    let list = Value::List(WzList::new(vec![Value::Int(42), Value::Int(43)]));
    let alias = list.clone();
    crate::memory::reset_runtime_counters();
    let sliced = vm
        .project_ref(&list, &[Proj::Slice(4)], base, site, false)
        .unwrap();
    assert_eq!(crate::memory::runtime_counters().retains, 2);
    assert!(
        matches!(&sliced, Value::List(items) if items.len() == 1 && matches!(items[0], Value::Int(42)))
    );
    assert!(values_equal(&list, &alias));
    drop(sliced);
    crate::memory::reset_runtime_counters();
    let selected = vm
        .project_ref(&list, &[Proj::Slice(4), Proj::Index(2)], base, site, false)
        .unwrap();
    assert!(matches!(selected, Value::Int(42)));
    assert_eq!(crate::memory::runtime_counters().retains, 2);
    let before = crate::memory::runtime_counters();
    assert!(
        vm.project_ref(&list, &[Proj::Slice(4), Proj::Index(3)], base, site, false)
            .is_err()
    );
    let after = crate::memory::runtime_counters();
    assert_eq!(after.retains - before.retains, 2);
    assert_eq!(
        after.allocations - before.allocations,
        after.logical_frees - before.logical_frees
    );
    assert!(values_equal(&list, &alias));

    let mut map = WzMap::default();
    map.insert(MapKey::of(&Value::Int(7)).unwrap(), list);
    let map = Value::Map(Heap::new(map));
    crate::memory::reset_runtime_counters();
    let result = vm
        .project_ref(
            &map,
            &[Proj::Key(0), Proj::Field(0), Proj::Index(2)],
            base,
            site,
            false,
        )
        .unwrap();
    assert!(matches!(result, Value::Int(42)));
    assert_eq!(crate::memory::runtime_counters().retains, 1);
    let before = crate::memory::runtime_counters();
    let failed = vm.project_ref(
        &map,
        &[Proj::Key(0), Proj::Field(0), Proj::Index(3)],
        base,
        site,
        false,
    );
    assert!(failed.is_err());
    let after = crate::memory::runtime_counters();
    assert_eq!(after.retains - before.retains, 1);
    assert_eq!(
        after.allocations - before.allocations,
        after.logical_frees - before.logical_frees
    );
    assert!(
        matches!(&map, Value::Map(map) if values_equal(map.get(&MapKey::of(&Value::Int(7)).unwrap()).unwrap(), &alias))
    );
}
