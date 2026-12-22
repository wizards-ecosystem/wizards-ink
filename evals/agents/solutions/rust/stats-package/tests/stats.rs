use stats::{EmptySample, mean, median};

#[test]
fn mean_and_median() {
    assert_eq!(mean(&[2.0, 9.0, 4.0, 7.0]), Ok(5.5));
    assert_eq!(median(&[2.0, 9.0, 4.0, 7.0]), Ok(5.5));
    assert_eq!(median(&[9.0, 2.0, 4.0]), Ok(4.0));
}

#[test]
fn an_empty_sample_is_refused() {
    assert_eq!(mean(&[]), Err(EmptySample));
    assert_eq!(median(&[]), Err(EmptySample));
}
