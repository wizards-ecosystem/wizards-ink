use super::*;

use std::collections::hash_map::DefaultHasher;

fn hash(key: &MapKey) -> u64 {
    let mut state = DefaultHasher::new();
    key.hash(&mut state);
    state.finish()
}

fn chain_leaf() -> Value {
    Value::Enum {
        id: EnumId(77),
        variant: 1,
        payload: Heap::new(Vec::new()),
    }
}

#[test]
fn reconstructed_subkeys_do_not_retain_unrelated_nodes() {
    let mut nested_set = WzSet::default();
    nested_set.insert(MapKey::of(&Value::Int(1)).expect("an Int key"));
    let mut nested_map = WzMap::default();
    let _ = nested_map.insert(
        MapKey::of(&Value::Int(2)).expect("an Int key"),
        Value::Bool(true),
    );
    let ballast = (0..10_000).map(Value::Int).collect();
    let value = Value::Tuple(Heap::new(vec![
        Value::Set(Heap::new(nested_set)),
        Value::Map(Heap::new(nested_map)),
        Value::List(WzList::new(ballast)),
    ]));

    let key = MapKey::of(&value).expect("a hashable tuple");
    assert!(key.arena.nodes.len() > 10_000);
    let Value::Tuple(reconstructed) = key.to_value() else {
        panic!("a tuple key reconstructs as a tuple")
    };
    let Value::Set(set) = &reconstructed[0] else {
        panic!("the first item is a Set")
    };
    let Value::Map(map) = &reconstructed[1] else {
        panic!("the second item is a Map")
    };

    assert_eq!(
        set.iter().next().expect("one Set item").arena.nodes.len(),
        1
    );
    assert_eq!(
        map.iter().next().expect("one Map item").0.arena.nodes.len(),
        1
    );
}

#[test]
fn detached_nested_keys_preserve_laws_and_insertion_order_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            const DEPTH: usize = 10_000;

            let mut deep = chain_leaf();
            for _ in 0..DEPTH {
                deep = Value::Enum {
                    id: EnumId(77),
                    variant: 0,
                    payload: Heap::new(vec![deep]),
                };
            }

            let one = MapKey::of(&Value::Int(1)).expect("an Int key");
            let two = MapKey::of(&Value::Int(2)).expect("an Int key");
            let nested_map = |reverse: bool| {
                let mut map = WzMap::default();
                if reverse {
                    let _ = map.insert(one.clone(), chain_leaf());
                    let _ = map.insert(two.clone(), deep.clone());
                } else {
                    let _ = map.insert(two.clone(), deep.clone());
                    let _ = map.insert(one.clone(), chain_leaf());
                }
                MapKey::of(&Value::Map(Heap::new(map))).expect("a nested Map key")
            };
            let map_written = nested_map(false);
            let map_reordered = nested_map(true);
            assert_eq!(map_written, map_reordered);
            assert_eq!(map_written.cmp(&map_reordered), Ordering::Equal);
            assert_eq!(hash(&map_written), hash(&map_reordered));

            let empty_map =
                MapKey::of(&Value::Map(Heap::new(WzMap::default()))).expect("an empty Map key");
            let nested_set = |map: MapKey, reverse: bool| {
                let mut set = WzSet::default();
                if reverse {
                    set.insert(empty_map.clone());
                    set.insert(map);
                } else {
                    set.insert(map);
                    set.insert(empty_map.clone());
                }
                MapKey::of(&Value::Set(Heap::new(set))).expect("a nested Set key")
            };
            let set_written = nested_set(map_written.clone(), false);
            let set_reordered = nested_set(map_reordered.clone(), true);
            assert_eq!(set_written, set_reordered);
            assert_eq!(set_written.cmp(&set_reordered), Ordering::Equal);
            assert_eq!(hash(&set_written), hash(&set_reordered));

            let mut singleton = WzSet::default();
            singleton.insert(empty_map.clone());
            let singleton =
                MapKey::of(&Value::Set(Heap::new(singleton))).expect("a singleton Set key");

            let outer_map = |reverse: bool| {
                let mut map = WzMap::default();
                if reverse {
                    let _ = map.insert(singleton.clone(), Value::Int(22));
                    let _ = map.insert(set_reordered.clone(), Value::Int(11));
                } else {
                    let _ = map.insert(set_written.clone(), Value::Int(11));
                    let _ = map.insert(singleton.clone(), Value::Int(22));
                }
                Value::Map(Heap::new(map))
            };
            let written = outer_map(false);
            let reordered = outer_map(true);
            let expected = MapKey::of(&reordered).expect("the reordered outer Map key");
            let written_key = MapKey::of(&written).expect("the written outer Map key");
            assert_eq!(written_key, expected);
            assert_eq!(written_key.cmp(&expected), Ordering::Equal);
            assert_eq!(hash(&written_key), hash(&expected));

            let ballast = (0..10_000).map(Value::Int).collect();
            let envelope =
                Value::Tuple(Heap::new(vec![written, Value::List(WzList::new(ballast))]));
            let envelope = MapKey::of(&envelope).expect("a tuple around the outer Map");
            let Value::Tuple(reconstructed) = envelope.to_value() else {
                panic!("the envelope reconstructs as a Tuple")
            };
            let reconstructed_outer = &reconstructed[0];
            let detached = MapKey::of(reconstructed_outer).expect("the detached outer Map");
            assert_eq!(detached, expected);
            assert_eq!(detached.cmp(&expected), Ordering::Equal);
            assert_eq!(hash(&detached), hash(&expected));

            let mut lookup = WzMap::default();
            lookup.insert(detached.clone(), Value::Bool(true));
            assert!(matches!(lookup.get(&expected), Some(Value::Bool(true))));
            let mut membership = WzSet::default();
            assert!(membership.insert(detached));
            assert!(membership.contains(&expected));

            let Value::Map(reconstructed_outer) = reconstructed_outer else {
                panic!("the first Tuple item is a Map")
            };
            let entries: Vec<_> = reconstructed_outer.iter().collect();
            assert!(matches!(entries[0].1, Value::Int(11)));
            assert!(matches!(entries[1].1, Value::Int(22)));
            let Value::Set(first_set) = entries[0].0.to_value() else {
                panic!("the first outer key is a Set")
            };
            let elements: Vec<_> = first_set.iter().collect();
            assert_eq!(elements[0], &map_written);
            assert_eq!(elements[1], &empty_map);

            let map_ref = elements[0].root_ref();
            let KeyView::Map(nested_entries) = map_ref.view() else {
                panic!("the first Set item is a Map")
            };
            assert!(matches!(
                map_ref.child(nested_entries[0].0).view(),
                KeyView::Int(2)
            ));
            assert!(matches!(
                map_ref.child(nested_entries[1].0).view(),
                KeyView::Int(1)
            ));
            assert!(matches!(
                elements[1].root_ref().view(),
                KeyView::Map(empty) if empty.is_empty()
            ));

            drop(deep);
        })
        .expect("a small-stack detachment test thread")
        .join()
        .expect("deep detached keys preserve their laws");
}

#[test]
fn a_unit_key_reads_back_as_unit() {
    let key = MapKey::of(&Value::Unit).unwrap();
    assert!(crate::interp::value::values_equal(
        &key.to_value(),
        &Value::Unit
    ));
}
