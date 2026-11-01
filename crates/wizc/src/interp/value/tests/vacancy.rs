use super::*;

#[test]
fn composed_vacancy_windows_mutate_the_unique_backing_in_place() {
    let list = WzList::new(vec![
        Value::Unit,
        Value::Int(1),
        Value::Unit,
        Value::Int(3),
        Value::Unit,
        Value::Int(5),
    ]);
    let allocation = list.storage.as_ptr();
    let mut root = Value::Tuple(Heap::new(vec![Value::List(list)]));
    let path = [
        ValueProjection::Field(0),
        ValueProjection::Slice(1, 5),
        ValueProjection::Slice(1, 3),
    ];
    assert_eq!(root.selected_list_len(&path), Some(2));
    let mut selected = path.to_vec();
    selected.push(ValueProjection::Index(0));
    assert!(root.remove_selected_vacancy(&selected));
    let Value::Tuple(fields) = &root else {
        unreachable!()
    };
    let Value::List(list) = &fields[0] else {
        unreachable!()
    };
    assert_eq!(allocation, list.storage.as_ptr());
    assert!(matches!(
        list.as_slice(),
        [
            Value::Unit,
            Value::Int(1),
            Value::Int(3),
            Value::Unit,
            Value::Int(5)
        ]
    ));
    assert!(!root.remove_selected_vacancy(&selected));
}

#[test]
fn removing_an_exact_vacancy_preserves_real_units_and_slice_storage() {
    let whole = WzList::new(vec![
        Value::Int(9),
        Value::Unit,
        Value::Unit,
        Value::Int(2),
        Value::Int(8),
    ]);
    let mut selected = whole.slice(1, 4);
    assert!(matches!(selected.remove(1), Value::Unit));
    assert!(matches!(selected.as_slice(), [Value::Unit, Value::Int(2)]));
    assert!(matches!(
        whole.as_slice(),
        [
            Value::Int(9),
            Value::Unit,
            Value::Unit,
            Value::Int(2),
            Value::Int(8)
        ]
    ));

    let mut unique = whole;
    unique.start = 1;
    unique.len = 3;
    let allocation = unique.storage.as_ptr();
    assert!(matches!(unique.remove(1), Value::Unit));
    assert_eq!(allocation, unique.storage.as_ptr());
    assert_eq!(unique.start, 1);
    assert!(matches!(
        unique.storage.as_slice(),
        [Value::Int(9), Value::Unit, Value::Int(2), Value::Int(8)]
    ));
    assert!(matches!(unique.as_slice(), [Value::Unit, Value::Int(2)]));
}
