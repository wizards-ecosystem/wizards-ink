use super::*;

use crate::ast::{Align, FmtKind, FormatSpec};

use super::render::render_float;

fn key(value: Value) -> MapKey {
    MapKey::of(&value).expect("a hashable key")
}

fn spec() -> FormatSpec {
    FormatSpec::default()
}

/// A `Map` or `Set` used as a key is canonicalized by sorting its entries,
/// and each comparison walks the subkeys structurally. That is the cost the
/// spec now names; this pins that it is paid on content and not on
/// insertion history, which is the property the sort exists for.
#[test]
fn a_collection_key_is_canonical_regardless_of_how_it_was_built() {
    let mut forward = WzMap::default();
    forward.insert(key(Value::Int(1)), Value::Int(10));
    forward.insert(key(Value::Int(2)), Value::Int(20));

    let mut backward = WzMap::default();
    backward.insert(key(Value::Int(2)), Value::Int(20));
    backward.insert(key(Value::Int(9)), Value::Int(90));
    backward.remove(&key(Value::Int(9)));
    backward.insert(key(Value::Int(1)), Value::Int(10));

    let left = key(Value::Map(Heap::new(forward)));
    let right = key(Value::Map(Heap::new(backward)));
    assert_eq!(left, right);

    let hash = |value: &MapKey| {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    };
    assert_eq!(hash(&left), hash(&right));

    let mut plain = WzSet::default();
    plain.insert(key(Value::Int(1)));
    plain.insert(key(Value::Int(2)));

    let mut churned = WzSet::default();
    churned.insert(key(Value::Int(2)));
    churned.insert(key(Value::Int(7)));
    churned.remove(&key(Value::Int(7)));
    churned.insert(key(Value::Int(1)));

    let left = key(Value::Set(Heap::new(plain)));
    let right = key(Value::Set(Heap::new(churned)));
    assert_eq!(left, right);
    assert_eq!(hash(&left), hash(&right));
}

#[test]
fn one_code_point_strings_need_no_heap_cell() {
    super::super::heap::reset_counters();
    let text = "a\u{e9}\u{301}\u{1f600}";
    let characters: Vec<Value> = text.chars().map(Value::character).collect();

    assert_eq!(
        characters
            .iter()
            .map(|value| match value {
                Value::Str(text) => {
                    assert!(text.is_inline());
                    text.as_str()
                }
                _ => unreachable!("chars produces strings"),
            })
            .collect::<String>(),
        text
    );
    assert_eq!(super::super::heap::counters().allocations, 0);
    drop(characters);
    assert_eq!(super::super::heap::counters().live, 0);

    let empty = Value::str("");
    let flag = Value::str("\u{1f1fa}\u{1f1f8}");
    assert_eq!(super::super::heap::counters().allocations, 2);
    drop((empty, flag));
    assert_eq!(super::super::heap::counters().live, 0);
}

#[test]
fn inline_and_heap_text_have_the_same_value_laws() {
    let inline = WzString::from_char('\u{e9}');
    let heap = WzString::from_heap(Heap::new("\u{e9}".to_string()));
    let hash = |text: &WzString| {
        let mut state = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut state);
        state.finish()
    };

    assert_eq!(inline, heap);
    assert_eq!(inline.cmp(&heap), Ordering::Equal);
    assert_eq!(hash(&inline), hash(&heap));
}

#[test]
fn string_repetition_checks_size_before_copying() {
    assert_eq!(repeat_text("ab", 3).unwrap(), "ababab");
    assert_eq!(repeat_text("é", 2).unwrap(), "éé");
    assert_eq!(repeat_text("", usize::MAX).unwrap(), "");
    assert_eq!(
        repeat_text("ab", usize::MAX),
        Err("repeat result is too large")
    );
}

/// Removal writes a tombstone rather than shifting, so the physical length
/// runs ahead of the live count until compaction pulls it back
/// ([ADR-0095]). What matters is that neither the order nor the index
/// notices: every live key still finds its own value afterwards.
#[test]
fn a_map_compacts_once_the_dead_outnumber_the_live() {
    let int = |value: &Value| match value {
        Value::Int(n) => *n,
        other => unreachable!("an Int, not {other:?}"),
    };
    let mut map = WzMap::default();
    for n in 0..64 {
        let _ = map.insert(key(Value::Int(n)), Value::Int(n * 10));
    }
    assert_eq!(map.physical_len(), 64);

    // Level with the threshold: 32 dead against 32 live do not outnumber
    // them, so nothing has moved.
    for n in 0..32 {
        assert_eq!(
            map.remove(&key(Value::Int(n))).as_ref().map(int),
            Some(n * 10)
        );
    }
    assert_eq!(map.len(), 32);
    assert_eq!(map.physical_len(), 64);

    // The next one crosses it and the tombstones go.
    assert_eq!(
        map.remove(&key(Value::Int(32))).as_ref().map(int),
        Some(320)
    );
    assert_eq!(map.len(), 31);
    assert_eq!(map.physical_len(), 31);

    // Order survived, and so did every key's own value.
    let live: Vec<i64> = map.iter().map(|(k, _)| int(&k.to_value())).collect();
    assert_eq!(live, (33..64).collect::<Vec<i64>>());
    for n in 33..64 {
        assert_eq!(map.get(&key(Value::Int(n))).map(int), Some(n * 10));
    }
    assert!(!map.contains(&key(Value::Int(32))));

    // Reinserting a removed key puts it at the end, as the chapter says.
    let _ = map.insert(key(Value::Int(0)), Value::Int(7));
    let last = map.iter().next_back().expect("a live entry");
    assert_eq!(int(&last.1), 7);
    assert_eq!(int(&last.0.to_value()), 0);
}

/// The oldest entry is read without walking what removal left behind
/// ([ADR-0097]). Retiring the front repeatedly is the eviction workload,
/// and it is the one that grows a dead prefix in front of the answer.
#[test]
fn the_oldest_entry_costs_nothing_to_find() {
    let mut map = WzMap::default();
    for n in 0..64 {
        let _ = map.insert(key(Value::Int(n)), Value::Int(n));
    }

    let int = |element: &MapKey| match element.to_value() {
        Value::Int(n) => n,
        other => unreachable!("an Int, not {other:?}"),
    };

    for n in 0..32 {
        let (oldest, _) = map.iter().next().expect("a live entry");
        assert_eq!(int(oldest), n);
        // Every position below the cursor is dead, so the walk from it is
        // one step however long the prefix behind it has grown.
        assert_eq!(map.live_at_or_after(0), n as usize);
        assert_eq!(map.front, n as usize);
        assert!(map.remove(&key(Value::Int(n))).is_some());
    }

    // Thirty-two dead do not outnumber thirty-two live, so the cursor is
    // carrying the whole dead prefix on its own here.
    assert_eq!(map.front, 32);
    assert_eq!(map.physical_len(), 64);

    // The removal that crosses the threshold compacts, and compaction
    // resets the cursor rather than stranding it past the live entries.
    assert!(map.remove(&key(Value::Int(32))).is_some());
    assert_eq!(map.front, 0);
    assert_eq!(map.physical_len(), 31);
    let (oldest, _) = map.iter().next().expect("a live entry");
    assert_eq!(int(oldest), 33);
}

/// A set is the map one column narrower, and holds the same two
/// properties: removal touches no other element's position, and
/// compaction restores a dense array without disturbing the order
/// ([ADR-0097]).
#[test]
fn a_set_compacts_once_the_dead_outnumber_the_live() {
    let int = |element: &MapKey| match element.to_value() {
        Value::Int(n) => n,
        other => unreachable!("an Int, not {other:?}"),
    };
    let mut set = WzSet::default();
    for n in 0..64 {
        assert!(set.insert(key(Value::Int(n))));
    }
    assert!(!set.insert(key(Value::Int(0))));
    assert_eq!(set.len(), 64);
    assert_eq!(set.physical_len(), 64);

    for n in 0..32 {
        assert!(set.remove(&key(Value::Int(n))));
        assert!(!set.remove(&key(Value::Int(n))));
    }
    assert_eq!(set.len(), 32);
    assert_eq!(set.physical_len(), 64);

    assert!(set.remove(&key(Value::Int(32))));
    assert_eq!(set.len(), 31);
    assert_eq!(set.physical_len(), 31);
    assert_eq!(set.front, 0);

    let live: Vec<i64> = set.iter().map(int).collect();
    assert_eq!(live, (33..64).collect::<Vec<i64>>());
    for n in 33..64 {
        assert!(set.contains(&key(Value::Int(n))));
    }
    assert!(!set.contains(&key(Value::Int(32))));

    // Removing and reinserting moves an element to the end; the physical
    // positions the iteration protocol walks stay in step with it.
    assert!(set.insert(key(Value::Int(0))));
    assert_eq!(int(set.iter().next_back().expect("a live element")), 0);
    let walked: Vec<i64> = (0..set.physical_len())
        .scan(0usize, |at, _| {
            let here = set.live_at_or_after(*at);
            *at = here + 1;
            (here < set.physical_len()).then(|| int(set.element_at(here)))
        })
        .collect();
    assert_eq!(walked, set.iter().map(int).collect::<Vec<i64>>());
}

#[test]
fn ordered_hash_containers_match_a_dense_model_under_mixed_operations() {
    fn next(seed: &mut u64) -> u64 {
        *seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        *seed
    }

    let as_int = |key: &MapKey| match key.to_value() {
        Value::Int(value) => value,
        other => unreachable!("an Int, not {other:?}"),
    };
    let value_int = |value: &Value| match value {
        Value::Int(value) => *value,
        other => unreachable!("an Int, not {other:?}"),
    };
    let mut map = WzMap::default();
    let mut map_model = Vec::<(i64, i64)>::new();
    let mut set = WzSet::default();
    let mut set_model = Vec::<i64>::new();
    let mut seed = 0x5eed_0097_u64;

    for step in 0..20_000_i64 {
        let candidate = (next(&mut seed) % 127) as i64;
        match next(&mut seed) % 6 {
            0 | 1 => {
                let _ = map.insert(key(Value::Int(candidate)), Value::Int(step));
                if let Some((_, value)) = map_model.iter_mut().find(|(key, _)| *key == candidate) {
                    *value = step;
                } else {
                    map_model.push((candidate, step));
                }
                let inserted = set.insert(key(Value::Int(candidate)));
                let model_inserted = !set_model.contains(&candidate);
                if model_inserted {
                    set_model.push(candidate);
                }
                assert_eq!(inserted, model_inserted);
            }
            2 | 3 => {
                let removed = map.remove(&key(Value::Int(candidate)));
                let expected = map_model
                    .iter()
                    .position(|(key, _)| *key == candidate)
                    .map(|at| map_model.remove(at).1);
                assert_eq!(removed.as_ref().map(value_int), expected);
                let removed = set.remove(&key(Value::Int(candidate)));
                let expected = set_model
                    .iter()
                    .position(|key| *key == candidate)
                    .map(|at| set_model.remove(at))
                    .is_some();
                assert_eq!(removed, expected);
            }
            4 => {
                assert_eq!(
                    map.get(&key(Value::Int(candidate))).map(value_int),
                    map_model
                        .iter()
                        .find(|(key, _)| *key == candidate)
                        .map(|(_, value)| *value)
                );
                assert_eq!(
                    set.contains(&key(Value::Int(candidate))),
                    set_model.contains(&candidate)
                );
            }
            _ => {
                let cloned = (map.clone(), set.clone());
                assert_eq!(
                    cloned
                        .0
                        .iter()
                        .map(|(key, _)| as_int(key))
                        .collect::<Vec<_>>(),
                    map_model.iter().map(|(key, _)| *key).collect::<Vec<_>>()
                );
                assert_eq!(cloned.1.iter().map(as_int).collect::<Vec<_>>(), set_model);
            }
        }

        let actual_map: Vec<_> = map
            .iter()
            .map(|(key, value)| {
                let Value::Int(value) = value else {
                    unreachable!("model values are Int")
                };
                (as_int(key), *value)
            })
            .collect();
        assert_eq!(actual_map, map_model);
        assert_eq!(set.iter().map(as_int).collect::<Vec<_>>(), set_model);
        assert_eq!(map.live, map.index.len());
        assert_eq!(set.live, set.index.len());
        assert!(map.entries[..map.front].iter().all(Option::is_none));
        assert!(set.entries[..set.front].iter().all(Option::is_none));
        assert!(map.physical_len() <= 2 * map.len());
        assert!(set.physical_len() <= 2 * set.len());
        for (key, at) in &map.index {
            assert_eq!(map.entry_at(*at).0, *key);
        }
        for (element, at) in &set.index {
            assert_eq!(set.element_at(*at), element);
        }
    }
}

#[test]
fn formats() {
    let world = World::new();
    let f = |v: &Value, s: FormatSpec| format_value(v, &s, &world);

    assert_eq!(
        f(
            &Value::Int(3),
            FormatSpec {
                width: Some(5),
                ..spec()
            }
        ),
        "    3"
    );
    assert_eq!(
        f(
            &Value::Int(3),
            FormatSpec {
                zero: true,
                width: Some(3),
                ..spec()
            }
        ),
        "003"
    );
    assert_eq!(
        f(
            &Value::Int(-3),
            FormatSpec {
                zero: true,
                width: Some(4),
                ..spec()
            }
        ),
        "-003"
    );
    assert_eq!(
        f(
            &Value::Int(1234567),
            FormatSpec {
                comma: true,
                ..spec()
            }
        ),
        "1,234,567"
    );
    assert_eq!(
        f(
            &Value::Float(19.994),
            FormatSpec {
                precision: Some(2),
                ..spec()
            }
        ),
        "19.99"
    );
    assert_eq!(
        f(
            &Value::Float(0.253),
            FormatSpec {
                precision: Some(1),
                kind: Some(FmtKind::Percent),
                ..spec()
            }
        ),
        "25.3%"
    );
    assert_eq!(
        f(
            &Value::Int(255),
            FormatSpec {
                kind: Some(FmtKind::HexLower),
                ..spec()
            }
        ),
        "ff"
    );
    assert_eq!(
        f(
            &Value::str("wzi"),
            FormatSpec {
                width: Some(6),
                ..spec()
            }
        ),
        "wzi   "
    );
    assert_eq!(
        f(
            &Value::str("wzi"),
            FormatSpec {
                align: Some(Align::Center),
                width: Some(7),
                ..spec()
            }
        ),
        "  wzi  "
    );
    assert_eq!(
        f(
            &Value::Int(7),
            FormatSpec {
                plus: true,
                ..spec()
            }
        ),
        "+7"
    );
}

#[test]
fn percent_formatting_stays_in_the_finite_domain() {
    let world = World::new();
    let percent = |value, precision| {
        format_value(
            &Value::Float(value),
            &FormatSpec {
                precision,
                kind: Some(FmtKind::Percent),
                ..spec()
            },
            &world,
        )
    };

    assert_eq!(percent(f64::MAX, None), "1.7976931348623157e310%");
    assert_eq!(percent(f64::from_bits(1), None), "5e-322%");
    assert_eq!(percent(-0.0, None), "-0.0%");
    assert_eq!(percent(-0.0, Some(2)), "-0.00%");
    assert_eq!(percent(1e-6, None), "0.0001%");
    assert_eq!(percent(1e-7, None), "1e-5%");
    assert_eq!(percent(1e13, None), "1000000000000000.0%");
    assert_eq!(percent(1e14, None), "1e16%");
    assert_eq!(percent(1.23456, Some(1)), "123.5%");
    assert_eq!(percent(0.125, Some(0)), "12%");
    let max_fixed = percent(f64::MAX, Some(0));
    assert_eq!(max_fixed.len(), 312);
    assert!(max_fixed.ends_with("00%"));

    assert_eq!(
        format_value(
            &Value::Float(f64::MAX),
            &FormatSpec {
                comma: true,
                kind: Some(FmtKind::Percent),
                ..spec()
            },
            &world,
        ),
        "1.7976931348623157e310%"
    );
    assert_eq!(
        format_value(
            &Value::Float(12345.0),
            &FormatSpec {
                comma: true,
                precision: Some(0),
                kind: Some(FmtKind::Percent),
                ..spec()
            },
            &world,
        ),
        "1,234,500%"
    );
}

#[test]
fn map_insertion_order() {
    let mut m = WzMap::default();
    let a = key(Value::str("a"));
    let b = key(Value::str("b"));
    m.insert(a.clone(), Value::Int(1));
    m.insert(b.clone(), Value::Int(2));
    m.insert(a.clone(), Value::Int(9));
    let keys: Vec<_> = m.iter().map(|(k, _)| k.clone()).collect();
    assert_eq!(keys, vec![a.clone(), b.clone()]);
    m.remove(&a);
    m.insert(a.clone(), Value::Int(3));
    let keys: Vec<_> = m.iter().map(|(k, _)| k.clone()).collect();
    assert_eq!(keys, vec![b, a]);
}

#[test]
fn set_insertion_order_and_equality_are_distinct() {
    let mut left = WzSet::default();
    let one = key(Value::Int(1));
    let two = key(Value::Int(2));
    left.insert(two.clone());
    left.insert(one.clone());
    left.insert(two.clone());
    assert_eq!(
        left.iter().cloned().collect::<Vec<_>>(),
        vec![two.clone(), one.clone()]
    );

    let mut right = WzSet::default();
    right.insert(one);
    right.insert(two);
    assert!(values_equal(
        &Value::Set(Heap::new(left)),
        &Value::Set(Heap::new(right))
    ));
}

#[test]
fn list_windows_share_then_detach_only_the_visible_value() {
    super::super::heap::reset_counters();
    let mut source = WzList::new((0..5).map(Value::Int).collect());
    let mut slice = source.slice(1, 4);
    let nested = slice.slice(1, 2);

    assert!(source.storage.ptr_eq(&slice.storage));
    assert!(slice.storage.ptr_eq(&nested.storage));
    assert_eq!(slice.start, 1);
    assert_eq!(nested.start, 2);

    source.as_mut_slice()[2] = Value::Int(20);
    assert!(!source.storage.ptr_eq(&slice.storage));
    assert!(values_equal(
        &Value::List(slice.clone()),
        &Value::List(WzList::new(vec![
            Value::Int(1),
            Value::Int(2),
            Value::Int(3),
        ])),
    ));

    slice.as_mut_slice()[0] = Value::Int(10);
    assert!(!slice.storage.ptr_eq(&nested.storage));
    assert_eq!(super::super::heap::counters().cow_clones, 2);
    assert_eq!(slice.storage.len(), slice.len());
    assert!(matches!(nested[0], Value::Int(2)));

    drop(source);
    assert!(matches!(slice[0], Value::Int(10)));
    slice.push(Value::Int(4));
    assert!(matches!(slice.pop(), Some(Value::Int(4))));
}

#[test]
fn list_window_laws_ignore_hidden_storage_and_handle_aliasing() {
    let source = WzList::new(vec![
        Value::Int(99),
        Value::Int(1),
        Value::Int(2),
        Value::Int(88),
    ]);
    let window = source.slice(1, 3);
    let plain = WzList::new(vec![Value::Int(1), Value::Int(2)]);
    let window_value = Value::List(window.clone());
    let plain_value = Value::List(plain);
    let world = World::new();

    assert!(values_equal(&window_value, &plain_value));
    assert_eq!(
        compare_values(world.desc, &window_value, &plain_value),
        Ordering::Equal
    );
    assert_eq!(render_debug(&window_value, &world), "[1, 2]");
    let window_key = key(window_value);
    assert_eq!(window_key, key(plain_value.clone()));
    assert!(values_equal(&window_key.to_value(), &plain_value));

    let mut target = WzList::new((0..5).map(Value::Int).collect());
    let replacement = target.slice(1, 4);
    target.replace_range(0..2, replacement);
    assert!(values_equal(
        &Value::List(target),
        &Value::List(WzList::new(vec![
            Value::Int(1),
            Value::Int(2),
            Value::Int(3),
            Value::Int(2),
            Value::Int(3),
            Value::Int(4),
        ])),
    ));
}

#[test]
fn list_windows_follow_the_vec_model_after_their_source_is_gone() {
    fn values(list: &WzList) -> Vec<i64> {
        list.iter()
            .map(|value| match value {
                Value::Int(value) => *value,
                _ => unreachable!("the model contains only Ints"),
            })
            .collect()
    }

    let desc = World::new().desc;
    for source_len in 0..=6 {
        for start in 0..=source_len {
            for end in start..=source_len {
                let source = WzList::new((0..source_len as i64).map(Value::Int).collect());
                let mut actual = source.slice(start, end);
                let mut model: Vec<i64> = (start as i64..end as i64).collect();
                drop(source);

                if !model.is_empty() {
                    actual.as_mut_slice()[0] = Value::Int(20);
                    model[0] = 20;
                }
                assert_eq!(values(&actual), model);

                actual.push(Value::Int(9));
                model.push(9);
                assert_eq!(values(&actual), model);
                assert_eq!(actual.start, 0);
                assert_eq!(actual.storage.len(), actual.len());

                assert!(matches!(actual.pop(), Some(Value::Int(9))));
                assert_eq!(model.pop(), Some(9));
                if model.len() > 1 {
                    let last = model.len() - 1;
                    actual.swap(0, last);
                    model.swap(0, last);
                }
                actual.sort_by(|left, right| compare_values(desc, left, right));
                model.sort();
                assert_eq!(values(&actual), model);

                if !model.is_empty() {
                    let replacement = actual.slice(0, 1);
                    let replacement_model = model[0..1].to_vec();
                    let at = model.len() / 2;
                    actual.replace_range(at..at, replacement);
                    model.splice(at..at, replacement_model);
                    assert_eq!(values(&actual), model);
                }
            }
        }
    }
}

#[test]
fn concatenating_unique_lists_reuses_the_left_storage() {
    super::super::heap::reset_counters();
    let joined = WzList::new(vec![Value::Int(1), Value::Int(2)])
        .concat(WzList::new(vec![Value::Int(3), Value::Int(4)]));
    let counters = super::super::heap::counters();

    assert!(values_equal(
        &Value::List(joined),
        &Value::List(WzList::new(vec![
            Value::Int(1),
            Value::Int(2),
            Value::Int(3),
            Value::Int(4),
        ])),
    ));
    assert_eq!(counters.allocations, 2);
    assert_eq!(counters.cow_clones, 0);
}

#[test]
fn every_recursive_heap_payload_drops_iteratively_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            const DEPTH: usize = 120_000;
            super::super::heap::reset_counters();
            let map_key = key(Value::Int(0));
            let mut value = Value::str("reclaimed");
            for depth in 0..DEPTH {
                value = match depth % 10 {
                    0 => Value::List(WzList::new(vec![value])),
                    1 => Value::Tuple(Heap::new(vec![value])),
                    2 => Value::Struct {
                        id: StructId(0),
                        fields: Heap::new(vec![value]),
                    },
                    3 => Value::Enum {
                        id: EnumId(0),
                        variant: 0,
                        payload: Heap::new(vec![value]),
                    },
                    4 => {
                        let mut map = WzMap::default();
                        let _ = map.insert(map_key.clone(), value);
                        Value::Map(Heap::new(map))
                    }
                    5 => Value::Deque(Heap::new(VecDeque::from([value]))),
                    6 => Value::Closure(Heap::new(ClosureValue {
                        module: ModuleId(0),
                        site: ClosureId::new(crate::ast::ItemId::Main, 0),
                        captures: vec![Capture::Snapshot(value)],
                        copy: false,
                    })),
                    7 => Value::Closure(Heap::new(ClosureValue {
                        module: ModuleId(0),
                        site: ClosureId::new(crate::ast::ItemId::Main, 0),
                        captures: vec![Capture::Cell(Heap::new(RefCell::new(value)))],
                        copy: false,
                    })),
                    8 => Value::Task(Heap::new(RefCell::new(TaskResult::Done(value)))),
                    _ => Value::Chan(Heap::new(RefCell::new(ChanState {
                        id: 0,
                        capacity: 1,
                        queue: VecDeque::from([value]),
                        closed: true,
                        senders: VecDeque::new(),
                        receivers: VecDeque::new(),
                    }))),
                };
            }

            let shared = value.clone();
            drop(Value::Tuple(Heap::new(vec![value, shared])));
            let counters = super::super::heap::counters();
            assert_eq!(counters.live, 0, "the deep graph was leaked");
            assert_eq!(counters.allocations, counters.logical_frees);
        })
        .expect("a small-stack recursive-value test thread")
        .join()
        .expect("iterative recursive-value destruction finishes");
}

#[test]
fn deep_keys_convert_hash_compare_and_render_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            const DEPTH: usize = 25_000;

            let mut original = Value::Int(7);
            for _ in 0..DEPTH {
                original = Value::List(WzList::new(vec![original]));
            }

            let key = MapKey::of(&original).expect("deep Lists are hashable");
            let equal = MapKey::of(&original).expect("the same key converts twice");
            assert_eq!(key, equal);
            assert_eq!(key.cmp(&equal), Ordering::Equal);

            let mut map = WzMap::default();
            let _ = map.insert(key.clone(), Value::Bool(true));
            assert!(matches!(map.get(&equal), Some(Value::Bool(true))));

            let mut set = WzSet::default();
            assert!(set.insert(key.clone()));
            assert!(set.contains(&equal));
            assert!(!set.insert(equal.clone()));

            let set_value = Value::Set(Heap::new(set));
            let shown = render_debug(&set_value, &World::new());
            assert!(shown.starts_with("Set([[["), "{shown}");
            assert!(shown.ends_with("]]])"), "{shown}");
            assert_eq!(shown.len(), DEPTH * 2 + "Set([7])".len());

            let recovered = key.to_value();
            assert!(values_equal(&original, &recovered));

            drop(set_value);
            drop(map);
            drop(key);
            drop(equal);
            drop(original);
            drop(recovered);
        })
        .expect("a small-stack key test thread")
        .join()
        .expect("deep key operations finish");
}

#[test]
fn finite_float_order_agrees_with_equality_across_bit_classes() {
    let subnormal = f64::from_bits(1);
    let values = [
        -f64::MAX,
        -1.0,
        -f64::MIN_POSITIVE,
        -subnormal,
        -0.0,
        0.0,
        subnormal,
        f64::MIN_POSITIVE,
        1.0,
        f64::MAX,
    ];
    let desc = World::new().desc;

    for &left in &values {
        assert!(checked_float(left).is_ok());
        for &right in &values {
            let left = Value::Float(left);
            let right = Value::Float(right);
            let order = compare_values(desc, &left, &right);
            assert_eq!(
                order == Ordering::Equal,
                values_equal(&left, &right),
                "{left:?} versus {right:?}"
            );
            assert_eq!(order, compare_values(desc, &right, &left).reverse());
        }
    }
}

#[test]
fn float_render() {
    // A `Float` never prints as an `Int` would. The two never mix
    // implicitly, so a reader of the output has nothing else to go on.
    assert_eq!(render_float(99.0), "99.0");
    assert_eq!(render_float(-0.0), "-0.0");
    assert_eq!(render_float(2.5), "2.5");
    // And an exponent rather than three hundred digits.
    assert_eq!(render_float(1e300), "1e300");
    assert_eq!(render_float(5e-324), "5e-324");
}
