mod metering;

use super::*;

#[test]
fn group_stays_flat_when_it_fits() {
    let control = crate::compiler_control::CompilerControl::new(
        crate::compiler_control::CompilerProfile::default(),
    );
    let mut arena = Arena::new(&control);
    let open = arena.text("f(").unwrap();
    let softline = arena.softline().unwrap();
    let arg = arena.text("x").unwrap();
    let close = arena.text(")").unwrap();
    let inner = arena
        .concat(Buffer::from_iter(&control, [softline, arg]).unwrap())
        .unwrap();
    let inner = arena.indent(inner).unwrap();
    let sl2 = arena.softline().unwrap();
    let body = arena
        .concat(Buffer::from_iter(&control, [open, inner, sl2, close]).unwrap())
        .unwrap();
    let doc = arena.group(body).unwrap();
    assert_eq!(arena.render(doc, 80).unwrap(), "f(x)\n");
    assert_eq!(arena.render(doc, 3).unwrap(), "f(\n    x\n)\n");
}

#[test]
fn a_hard_break_forces_every_enclosing_group() {
    let control = crate::compiler_control::CompilerControl::new(
        crate::compiler_control::CompilerProfile::default(),
    );
    let mut arena = Arena::new(&control);
    let x = arena.text("x").unwrap();
    let hl = arena.hardline().unwrap();
    let y = arena.text("y").unwrap();
    let body = arena
        .concat(Buffer::from_iter(&control, [x, hl, y]).unwrap())
        .unwrap();
    let doc = arena.group(body).unwrap();
    assert_eq!(arena.render(doc, 1000).unwrap(), "x\ny\n");
}

#[test]
fn blank_emits_one_empty_line() {
    let control = crate::compiler_control::CompilerControl::new(
        crate::compiler_control::CompilerProfile::default(),
    );
    let mut arena = Arena::new(&control);
    let x = arena.text("x").unwrap();
    let b = arena.blank().unwrap();
    let y = arena.text("y").unwrap();
    let doc = arena
        .concat(Buffer::from_iter(&control, [x, b, y]).unwrap())
        .unwrap();
    assert_eq!(arena.render(doc, 80).unwrap(), "x\n\ny\n");
}

#[test]
fn deeply_nested_layouts_fit_an_ordinary_stack() {
    std::thread::spawn(|| {
        let control = crate::compiler_control::CompilerControl::new(
            crate::compiler_control::CompilerProfile::default(),
        );
        let mut arena = Arena::new(&control);
        let first = arena.text("界").unwrap();
        let line = arena.line().unwrap();
        let last = arena.text("x").unwrap();
        let mut body = arena
            .concat(Buffer::from_iter(&control, [first, line, last]).unwrap())
            .unwrap();
        let empty = arena.nil().unwrap();
        for _ in 0..20_000 {
            body = arena
                .concat(Buffer::from_iter(&control, [empty, body]).unwrap())
                .unwrap();
        }
        let doc = arena.group(body).unwrap();
        assert_eq!(arena.render(doc, 4).unwrap(), "界 x\n");
        assert_eq!(arena.render(doc, 3).unwrap(), "界\nx\n");
    })
    .join()
    .expect("document fitting and rendering fit the ordinary thread stack");
}

#[test]
fn fitting_a_group_includes_the_following_document() {
    let control = crate::compiler_control::CompilerControl::new(
        crate::compiler_control::CompilerProfile::default(),
    );
    let mut arena = Arena::new(&control);
    let first = arena.text("a").unwrap();
    let line = arena.line().unwrap();
    let last = arena.text("b").unwrap();
    let body = arena
        .concat(Buffer::from_iter(&control, [first, line, last]).unwrap())
        .unwrap();
    let group = arena.group(body).unwrap();
    let suffix = arena.text("!").unwrap();
    let doc = arena
        .concat(Buffer::from_iter(&control, [group, suffix]).unwrap())
        .unwrap();
    assert_eq!(arena.render(doc, 4).unwrap(), "a b!\n");
    assert_eq!(arena.render(doc, 3).unwrap(), "a\nb!\n");
}
