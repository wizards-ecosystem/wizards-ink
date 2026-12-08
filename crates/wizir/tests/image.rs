use std::path::Path;

#[test]
fn a_seed_image_verifies_and_encodes_to_its_own_bytes_without_the_compiler() {
    let seed =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/wirm_image/collections.wzm");
    let bytes = std::fs::read(&seed).expect("the seed image");
    let program = wizir::image::decode(&bytes).unwrap_or_else(|error| {
        panic!(
            "the seed does not decode ({error}); after a change to the image format or the built-in              types, write the seeds again: cargo run -p wizc --example image_seeds"
        )
    });
    assert_eq!(
        wizir::image::encode(&program).expect("a decoded program encodes"),
        bytes
    );
}
