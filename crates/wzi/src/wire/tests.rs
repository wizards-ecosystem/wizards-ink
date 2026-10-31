use std::io::Cursor;

use super::{
    DetailedLine, Line, LineEnding, read_line_with_limit, read_line_with_limit_and_ending,
};

#[test]
fn the_limit_counts_content_and_preserves_the_next_line() {
    let mut input = Cursor::new(b"1234\r\n12345\nnext".to_vec());
    assert!(matches!(
        read_line_with_limit(&mut input, 4).unwrap(),
        Line::Bytes(bytes) if bytes == b"1234"
    ));
    assert!(matches!(
        read_line_with_limit(&mut input, 4).unwrap(),
        Line::TooLong
    ));
    assert!(matches!(
        read_line_with_limit(&mut input, 4).unwrap(),
        Line::Bytes(bytes) if bytes == b"next"
    ));
    assert!(matches!(
        read_line_with_limit(&mut input, 4).unwrap(),
        Line::Eof
    ));
}

#[test]
fn an_unterminated_oversized_line_is_drained_without_becoming_eof() {
    let mut input = Cursor::new(b"12345".to_vec());
    assert!(matches!(
        read_line_with_limit(&mut input, 4).unwrap(),
        Line::TooLong
    ));
    assert!(matches!(
        read_line_with_limit(&mut input, 4).unwrap(),
        Line::Eof
    ));
}

#[test]
fn a_carriage_return_only_counts_as_content_without_a_newline() {
    let mut input = Cursor::new(b"1234\r".to_vec());
    assert!(matches!(
        read_line_with_limit(&mut input, 4).unwrap(),
        Line::TooLong
    ));
}

#[test]
fn callers_that_need_framing_can_distinguish_line_endings() {
    let mut input = Cursor::new(b"crlf\r\nlf\nlast".to_vec());
    assert!(matches!(
        read_line_with_limit_and_ending(&mut input, 8).unwrap(),
        DetailedLine::Bytes(bytes, LineEnding::CrLf) if bytes == b"crlf"
    ));
    assert!(matches!(
        read_line_with_limit_and_ending(&mut input, 8).unwrap(),
        DetailedLine::Bytes(bytes, LineEnding::Lf) if bytes == b"lf"
    ));
    assert!(matches!(
        read_line_with_limit_and_ending(&mut input, 8).unwrap(),
        DetailedLine::Bytes(bytes, LineEnding::Eof) if bytes == b"last"
    ));
}
