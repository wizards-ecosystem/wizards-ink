use wit_component::{ComponentEncoder, StringEncoding, embed_component_metadata};
use wit_parser::Resolve;

pub(super) fn assemble(wits: &[&str], wat: &str, world: &str) -> Vec<u8> {
    let mut resolve = Resolve::default();
    let mut package = None;
    for wit in wits {
        package = Some(resolve.push_str("fixture.wit", wit).unwrap());
    }
    let package = package.expect("a package");
    let world = resolve.select_world(&[package], Some(world)).unwrap();
    let mut module = wat::parse_str(wat).unwrap();
    embed_component_metadata(&mut module, &resolve, world, StringEncoding::UTF8, false).unwrap();
    ComponentEncoder::default()
        .module(&module)
        .unwrap()
        .validate(true)
        .encode()
        .unwrap()
}
