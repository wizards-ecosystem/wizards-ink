use crate::native::NativeProgram;
use crate::native::eligibility::{
    DirectParameterKind, direct_body_candidates, direct_parameter_analysis, regional_kinds,
};
use crate::native::fusion::collect_tree_schemas;
use crate::native::helpers::RELEASE_CALLS;

const TAGGED_INT: &str = "\
struct Box<T> {
    item: T
}

fn boxed(n: Int) -> Box<Int> {
    Box(item: n)
}

fn weight<T: Copy>(x: T) -> Int {
    1
}

fn measure<T: Copy>(b: Box<T>) -> Int {
    weight(b.item)
}

fn main() uses io {
    var sum = 0
    for i in 0..2000 {
        sum += measure(boxed(i))
    }
    print(\"{sum}\")
}
";

const TAGGED_LIST: &str = "\
struct Box<T> {
    item: T
}

fn boxed(n: Int) -> Box<Int> {
    Box(item: n)
}

fn weight<T: Copy>(x: T) -> Int {
    1
}

fn measure<T: Copy>(b: Box<T>) -> Int {
    weight(b.item)
}

fn main() uses io {
    var sum = measure(boxed(0))
    let xs = [1, 2, 3]
    for _ in 0..2000 {
        sum += weight(xs)
    }
    print(\"{sum}\")
}
";

const INOUT_LOOP: &str = "\
fn main() uses io {
    var xs: List<Int> = []
    for i in 0..64 {
        xs.push(i)
    }
    for _ in 0..20 {
        for inout x in &xs {
            x += 1
        }
    }
    print(\"{xs[0]} {xs[63]}\")
}
";

fn parameter_kinds(source: &str) -> Vec<(String, Vec<DirectParameterKind>)> {
    let (_, program) = crate::native::guards::tests::compile(source);
    let direct = direct_body_candidates(&program, &vec![false; program.bodies.len()]);
    let kinds: Vec<_> = program
        .bodies
        .iter()
        .map(|body| regional_kinds(body, &program))
        .collect();
    let (schemas, _) = collect_tree_schemas(&program, &kinds);
    let analysis = direct_parameter_analysis(&program, &direct, &schemas);
    program
        .bodies
        .iter()
        .map(|body| body.name.clone())
        .zip(analysis.kinds)
        .collect()
}

fn kinds_of<'kinds>(
    kinds: &'kinds [(String, Vec<DirectParameterKind>)],
    name: &str,
) -> &'kinds [DirectParameterKind] {
    &kinds
        .iter()
        .find(|(body, _)| body == name)
        .expect("the named body exists")
        .1
}

/// A schema holds an `Int` in `Box`'s field, so `weight` takes the payload with its tag.
#[test]
fn a_projection_is_a_tree_only_where_no_schema_holds_a_scalar_there() {
    let kinds = parameter_kinds(
        "struct Box<T> {
    item: T
}

fn boxed(n: Int) -> Box<Int> {
    Box(item: n)
}

fn weight<T: Copy>(x: T) -> Int {
    1
}

fn measure<T: Copy>(b: Box<T>) -> Int {
    weight(b.item)
}

fn main() uses io {
    print(\"{measure(boxed(3))}\")
}
",
    );
    assert!(kinds_of(&kinds, "weight") == [DirectParameterKind::Tagged]);
    assert!(kinds_of(&kinds, "measure") == [DirectParameterKind::Tree]);
}

/// The arm's variant test narrows the payload's schemas to `Some`'s, past `Node`'s `Int` field 0.
#[test]
fn a_match_arm_reads_the_schemas_of_its_variant() {
    let kinds = parameter_kinds(
        "struct Node {
    value: Int
    left: Node?
    right: Node?
}

fn build(depth: Int) -> Node? {
    if depth == 0 {
        None
    } else {
        Some(Node(value: depth, left: build(depth - 1), right: build(depth - 1)))
    }
}

fn sum(node: Node?) -> Int {
    match node {
        Some(node) => node.value + sum(node.left) + sum(node.right)
        None => 0
    }
}

fn main() uses io {
    print(\"{sum(build(3))}\")
}
",
    );
    assert!(kinds_of(&kinds, "sum") == [DirectParameterKind::Tree]);
}

/// `weight` returns inline given an `Int`, and a list, which a release must drop, takes the trampoline.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_tagged_argument_takes_a_guarded_return_inline_only_where_its_release_clears_it() {
    for (source, call_exits) in [(TAGGED_INT, 2), (TAGGED_LIST, 2_000)] {
        let (checked, program) = crate::native::guards::tests::compile(source);
        let native = NativeProgram::compile(&program).expect("the program lowers natively");
        let (_, transitions) = crate::native::guards::tests::compare(&program, &checked, &native);
        assert_eq!(transitions.call_exits, call_exits, "{transitions:?}");
    }
}

/// Each step releases its `Int` and `Unit` hole inline; each of the 20 rounds calls the helper once.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn an_inout_loop_releases_its_elements_inline() {
    let (checked, program) = crate::native::guards::tests::compile(INOUT_LOOP);
    let native = NativeProgram::compile(&program).expect("the program lowers natively");
    RELEASE_CALLS.set(0);
    let (_, transitions) = crate::native::guards::tests::compare(&program, &checked, &native);
    let refused: Vec<_> = program
        .bodies
        .iter()
        .enumerate()
        .flat_map(|(index, body)| {
            let native = crate::native::tests::native_instructions(&program, index);
            body.code
                .iter()
                .enumerate()
                .filter_map(move |(pc, op)| (!native[pc]).then_some((body.name.as_str(), pc, op)))
        })
        .collect();
    assert_eq!(transitions.region_starts, 2, "{transitions:?}: {refused:?}");
    assert_eq!(RELEASE_CALLS.get(), 20);
}
