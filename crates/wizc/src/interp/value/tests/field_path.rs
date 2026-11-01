use super::*;

fn old_take(value: &mut Value, path: &[u32]) -> Option<Value> {
    let Some((first, rest)) = path.split_first() else {
        return Some(std::mem::replace(value, Value::unit()));
    };
    match value {
        Value::Struct { fields, .. }
        | Value::Tuple(fields)
        | Value::Enum {
            payload: fields, ..
        } => {
            if fields.is_unique() {
                old_take(fields.make_mut().get_mut(*first as usize)?, rest)
            } else {
                fields.get(*first as usize)?.copy_fields(rest)
            }
        }
        Value::List(items) => old_take(items.as_mut_slice().get_mut(*first as usize)?, rest),
        _ => None,
    }
}

fn nested() -> Value {
    Value::Tuple(Heap::new(vec![
        Value::List(WzList::new(vec![
            Value::Enum {
                id: crate::check::types::EnumId(7),
                variant: 0,
                payload: Heap::new(vec![
                    Value::Struct {
                        id: crate::check::types::StructId(8),
                        fields: Heap::new(vec![Value::Int(23), Value::Int(24)]),
                    },
                    Value::Int(25),
                ]),
            },
            Value::Int(26),
        ])),
        Value::Int(27),
    ]))
}

#[test]
fn iterative_field_take_preserves_the_recursive_unique_and_shared_results() {
    for path in [vec![], vec![0], vec![0, 0], vec![0, 0, 0], vec![0, 0, 0, 0]] {
        for shared in [false, true] {
            let mut old = nested();
            let mut new = nested();
            let old_alias = shared.then(|| old.clone());
            let new_alias = shared.then(|| new.clone());
            assert_eq!(
                format!("{:?}", old_take(&mut old, &path)),
                format!("{:?}", new.take_fields(&path))
            );
            assert_eq!(format!("{old:?}"), format!("{new:?}"));
            assert_eq!(format!("{old_alias:?}"), format!("{new_alias:?}"));
        }
    }
    let mut value = nested();
    let selected = value.copy_fields(&[0, 0, 0, 0]);
    assert!(matches!(selected, Some(Value::Int(23))));
    assert!(matches!(
        value.take_fields(&[0, 0, 0, 0]),
        Some(Value::Int(23))
    ));
    assert!(matches!(
        value.copy_fields(&[0, 0, 0, 0]),
        Some(Value::Unit)
    ));
    assert!(matches!(
        value.copy_fields(&[0, 0, 0, 1]),
        Some(Value::Int(24))
    ));
}

#[test]
fn shared_inner_list_detaches_before_the_shared_aggregate_suffix_is_copied() {
    fn list_in(value: &Value) -> &WzList {
        let Value::Tuple(fields) = value else {
            unreachable!()
        };
        let Value::List(list) = &fields[0] else {
            unreachable!()
        };
        list
    }
    let mut old = nested();
    let mut new = nested();
    let old_alias = list_in(&old).clone();
    let new_alias = list_in(&new).clone();
    let old_allocation = list_in(&old).storage.as_ptr();
    let new_allocation = list_in(&new).storage.as_ptr();
    assert!(!list_in(&new).storage.is_unique());
    let path = [0, 0, 0, 0];
    assert_eq!(
        format!("{:?}", old_take(&mut old, &path)),
        format!("{:?}", new.take_fields(&path))
    );
    assert_eq!(format!("{old:?}"), format!("{new:?}"));
    assert_eq!(format!("{old_alias:?}"), format!("{new_alias:?}"));
    assert_ne!(list_in(&old).storage.as_ptr(), old_allocation);
    assert_ne!(list_in(&new).storage.as_ptr(), new_allocation);
    assert_eq!(old_alias.storage.as_ptr(), old_allocation);
    assert_eq!(new_alias.storage.as_ptr(), new_allocation);
    assert!(matches!(new.copy_fields(&path), Some(Value::Int(23))));
}

#[test]
fn invalid_field_take_does_not_detach_shared_list_or_transfer_a_prefix() {
    for path in [[0, 7].as_slice(), &[0, 0, 0, 9], &[0, 0, 0, 0, 0]] {
        let mut value = nested();
        let Value::Tuple(fields) = &value else {
            unreachable!()
        };
        let Value::List(list) = &fields[0] else {
            unreachable!()
        };
        let list_alias = list.clone();
        let allocation = list.storage.as_ptr();
        let before = format!("{value:?}");
        for _ in 0..2 {
            assert!(value.take_fields(path).is_none());
            assert_eq!(format!("{value:?}"), before);
            let Value::Tuple(fields) = &value else {
                unreachable!()
            };
            let Value::List(list) = &fields[0] else {
                unreachable!()
            };
            assert_eq!(list.storage.as_ptr(), allocation);
            assert!(!list.storage.is_unique());
        }
        assert_eq!(list_alias.storage.as_ptr(), allocation);
    }
}

#[test]
fn long_field_paths_transfer_on_a_small_stack_without_recursive_descent() {
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(|| {
            let mut value = Value::Int(31);
            for _ in 0..4096 {
                value = Value::Tuple(Heap::new(vec![value]));
            }
            let path = vec![0; 4096];
            assert!(matches!(value.copy_fields(&path), Some(Value::Int(31))));
            assert!(matches!(value.take_fields(&path), Some(Value::Int(31))));
            loop {
                let Value::Tuple(mut fields) = value else {
                    break;
                };
                value = fields.make_mut().pop().expect("one nested field");
            }
            assert!(matches!(value, Value::Unit));
        })
        .expect("small-stack thread")
        .join()
        .expect("iterative traversal");
}
