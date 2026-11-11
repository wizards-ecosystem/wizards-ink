use super::*;

#[test]
fn equality_reads_every_position_of_the_longer_operand() {
    let guess = *b"0123456789abcdef";
    for other in [
        *b"0123456789abcdef",
        *b"X123456789abcdef",
        *b"0123456789abcdeX",
    ] {
        assert_eq!(compare(&guess, &other).1, guess.len());
    }
    assert_eq!(compare(&guess, &guess), (true, 16));
    assert_eq!(compare(&guess, b"0123456789abcdeX"), (false, 16));
    assert_eq!(compare(b"abc", b"abcd"), (false, 4));
    assert_eq!(compare(b"abcd", b"abc"), (false, 4));
    assert_eq!(compare(b"", b""), (true, 0));
}

#[test]
fn a_secret_never_shows_its_bytes() {
    let secret = Value::secret(b"hunter2".to_vec());
    assert_eq!(format!("{secret:?}"), "Secret(<redacted>)");
}
