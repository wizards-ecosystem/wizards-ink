fn main() {
    let data = wizards_ink_fuzz::input();
    if data.len() > 4096 {
        return;
    }
    let Some(source) = wizards_ink_fuzz::generated_source(&data) else {
        return;
    };
    wizards_ink_fuzz::compare_backends(&source).unwrap_or_else(|error| panic!("{error}"));
}
