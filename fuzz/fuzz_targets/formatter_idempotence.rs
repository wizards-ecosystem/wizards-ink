fn main() {
    let data = wizards_ink_fuzz::input();
    let source = wizards_ink_fuzz::source(&data, 0, wizards_ink_fuzz::MAX_SOURCE_BYTES);
    let Ok(once) = wizc::fmt::format(&source) else {
        return;
    };
    let twice = wizc::fmt::format(&once).expect("formatter output remains formattable");
    assert_eq!(once, twice);
}
