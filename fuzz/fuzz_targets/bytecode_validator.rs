fn main() {
    let data = wizards_ink_fuzz::input();
    if data.len() > 1024 * 1024 {
        return;
    }
    let Ok(image) = wizrt::decode(&data) else {
        return;
    };
    image.validate().expect("decoded images are valid");
    let canonical = wizrt::encode(&image).expect("decoded images encode");
    assert_eq!(canonical, data);
    assert_eq!(wizrt::decode(&canonical), Ok(image));
}
