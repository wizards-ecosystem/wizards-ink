mod metering;

use super::*;

#[test]
fn group_stays_flat_when_it_fits() {
    let control = crate::compiler_control::CompilerControl::new(
        crate::compiler_control::CompilerProfile::default(),
    );
    let mut a = Arena::new(&control);
    let open = a.text("f(").unwrap();
    let sl = a.softline().unwrap();
    let arg = a.text("x").unwrap();
    let close = a.text(")").unwrap();
    let inner = a
        .concat(Buffer::from_iter(&control, [sl, arg]).unwrap())
        .unwrap();
    let inner = a.indent(inner).unwrap();
    let sl2 = a.softline().unwrap();
    let body = a
        .concat(Buffer::from_iter(&control, [open, inner, sl2, close]).unwrap())
        .unwrap();
    let doc = a.group(body).unwrap();
    assert_eq!(a.render(doc, 80).unwrap(), "f(x)\n");
    assert_eq!(a.render(doc, 3).unwrap(), "f(\n    x\n)\n");
}

#[test]
fn a_hard_break_forces_every_enclosing_group() {
    let control = crate::compiler_control::CompilerControl::new(
        crate::compiler_control::CompilerProfile::default(),
    );
    let mut a = Arena::new(&control);
    let x = a.text("x").unwrap();
    let hl = a.hardline().unwrap();
    let y = a.text("y").unwrap();
    let body = a
        .concat(Buffer::from_iter(&control, [x, hl, y]).unwrap())
        .unwrap();
    let doc = a.group(body).unwrap();
    assert_eq!(a.render(doc, 1000).unwrap(), "x\ny\n");
}

#[test]
fn blank_emits_one_empty_line() {
    let control = crate::compiler_control::CompilerControl::new(
        crate::compiler_control::CompilerProfile::default(),
    );
    let mut a = Arena::new(&control);
    let x = a.text("x").unwrap();
    let b = a.blank().unwrap();
    let y = a.text("y").unwrap();
    let doc = a
        .concat(Buffer::from_iter(&control, [x, b, y]).unwrap())
        .unwrap();
    assert_eq!(a.render(doc, 80).unwrap(), "x\n\ny\n");
}

#[test]
fn deeply_nested_layouts_fit_an_ordinary_stack() {
    std::thread::spawn(|| {
        let control = crate::compiler_control::CompilerControl::new(
            crate::compiler_control::CompilerProfile::default(),
        );
        let mut a = Arena::new(&control);
        let first = a.text("界").unwrap();
        let line = a.line().unwrap();
        let last = a.text("x").unwrap();
        let mut body = a
            .concat(Buffer::from_iter(&control, [first, line, last]).unwrap())
            .unwrap();
        let empty = a.nil().unwrap();
        for _ in 0..20_000 {
            body = a
                .concat(Buffer::from_iter(&control, [empty, body]).unwrap())
                .unwrap();
        }
        let doc = a.group(body).unwrap();
        assert_eq!(a.render(doc, 4).unwrap(), "界 x\n");
        assert_eq!(a.render(doc, 3).unwrap(), "界\nx\n");
    })
    .join()
    .expect("document fitting and rendering fit the ordinary thread stack");
}

#[test]
fn fitting_a_group_includes_the_following_document() {
    let control = crate::compiler_control::CompilerControl::new(
        crate::compiler_control::CompilerProfile::default(),
    );
    let mut a = Arena::new(&control);
    let first = a.text("a").unwrap();
    let line = a.line().unwrap();
    let last = a.text("b").unwrap();
    let body = a
        .concat(Buffer::from_iter(&control, [first, line, last]).unwrap())
        .unwrap();
    let group = a.group(body).unwrap();
    let suffix = a.text("!").unwrap();
    let doc = a
        .concat(Buffer::from_iter(&control, [group, suffix]).unwrap())
        .unwrap();
    assert_eq!(a.render(doc, 4).unwrap(), "a b!\n");
    assert_eq!(a.render(doc, 3).unwrap(), "a\nb!\n");
}
