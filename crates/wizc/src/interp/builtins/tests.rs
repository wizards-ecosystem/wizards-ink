use super::*;

#[test]
fn retained_arguments_keep_their_original_parameter_identity() {
    let mut args = BuiltinArgs::new(
        vec![Value::Int(1), Value::Int(2), Value::Int(3)],
        &[false, true, false],
    );
    assert!(matches!(args.swap_remove(0), Value::Int(1)));
    let retained = args.retained(&[false, true, false]);
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].param, 1);
    assert!(matches!(retained[0].value, Value::Int(2)));
}

#[test]
fn unretained_arguments_reuse_the_call_buffer() {
    let values = vec![Value::Int(1), Value::Int(2)];
    let allocation = values.as_ptr();
    let args = BuiltinArgs::new(values, &[false, false]);
    assert!(args.params.is_none());
    assert_eq!(args.values.as_ptr(), allocation);
}

#[test]
fn an_all_false_retain_mask_allocates_nothing() {
    let mut retain = RetainMask::default();
    retain.push(false);
    retain.push(false);
    assert!(retain.as_slice().is_empty());

    retain.push(true);
    retain.push(false);
    assert_eq!(retain.as_slice(), [false, false, true, false]);
}
