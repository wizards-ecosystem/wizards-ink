use std::path::Path;

#[test]
fn a_seed_image_verifies_and_encodes_to_its_own_bytes_without_the_compiler() {
    let seed =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/wirm_image/collections.wzm");
    let bytes = std::fs::read(&seed).expect("the seed image");
    let program = wizir::image::decode(&bytes).expect("the seed verifies");
    assert_eq!(
        wizir::image::encode(&program).expect("a decoded program encodes"),
        bytes
    );
}
