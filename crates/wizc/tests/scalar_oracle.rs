#[path = "support/backends.rs"]
mod backends;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use wizc::{interp, project, vm};

macro_rules! conversions {
    ($value:expr, $from:ty; $($to:ty),*) => {{
        let mut out = Vec::new();
        $(
            if <$to as Domain>::NAME != <$from as Domain>::NAME {
                out.push(shown(<$to>::try_from($value).ok()));
            }
        )*
        out.join(" ")
    }};
}

macro_rules! domain {
    ($t:ty, $name:literal, signed) => {
        domain!(@common $t, $name, true, {
            fn signed(self) -> Option<String> {
                Some(format!(
                    "{} {} {} {} {} {}",
                    shown(self.checked_neg()),
                    self.wrapping_neg(),
                    self.saturating_neg(),
                    shown(self.checked_abs()),
                    self.wrapping_abs(),
                    self.saturating_abs(),
                ))
            }

            fn division(self, other: Self) -> Option<String> {
                (other != 0).then(|| {
                    format!("{} {}", self.wrapping_div(other), self.saturating_div(other))
                })
            }
        });
    };
    ($t:ty, $name:literal, unsigned) => {
        domain!(@common $t, $name, false, {
            fn signed(self) -> Option<String> {
                None
            }

            fn division(self, _: Self) -> Option<String> {
                None
            }
        });
    };
    (@common $t:ty, $name:literal, $signed:expr, { $($extra:tt)* }) => {
        impl Domain for $t {
            const NAME: &'static str = $name;
            const SIGNED: bool = $signed;
            const BITS: u32 = <$t>::BITS;

            fn samples() -> Vec<Self> {
                let mut values = vec![
                    <$t>::MIN,
                    <$t>::MIN + 1,
                    0,
                    1,
                    2,
                    3,
                    <$t>::MAX / 2,
                    <$t>::MAX - 1,
                    <$t>::MAX,
                ];
                if $signed {
                    values.push((0 as $t).wrapping_sub(1));
                    values.push((0 as $t).wrapping_sub(2));
                }
                values.sort();
                values.dedup();
                values
            }

            fn arithmetic(self, other: Self) -> String {
                format!(
                    "{} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
                    shown(self.checked_add(other)),
                    shown(self.checked_sub(other)),
                    shown(self.checked_mul(other)),
                    shown(self.checked_div(other)),
                    shown(if other == 0 { None } else { Some(self.wrapping_rem(other)) }),
                    self.wrapping_add(other),
                    self.wrapping_sub(other),
                    self.wrapping_mul(other),
                    self.saturating_add(other),
                    self.saturating_sub(other),
                    self.saturating_mul(other),
                    self & other,
                    self | other,
                    self ^ other,
                    !self,
                    self < other,
                    self == other,
                    self.min(other),
                    self.max(other),
                    self.count_ones(),
                )
            }

            $($extra)*

            fn plain(self, other: Self) -> [Option<Self>; 5] {
                [
                    self.checked_add(other),
                    self.checked_sub(other),
                    self.checked_mul(other),
                    self.checked_div(other),
                    (other != 0).then(|| self.wrapping_rem(other)),
                ]
            }

            fn shifted(self, count: i64) -> (Option<Self>, Option<Self>) {
                match u32::try_from(count).ok().filter(|count| *count < <$t>::BITS) {
                    Some(count) => (Some(self << count), Some(self >> count)),
                    None => (None, None),
                }
            }

            fn bits(self, other: Self) -> [Self; 4] {
                [self & other, self | other, self ^ other, !self]
            }

            fn ones(self) -> u32 {
                self.count_ones()
            }

            fn negative(self) -> bool {
                self < (0 as $t)
            }

            fn magnitude(self) -> u128 {
                if self.negative() {
                    (self as i128).unsigned_abs()
                } else {
                    self as u128
                }
            }

            fn conversions(self) -> String {
                let converted = conversions!(
                    self, $t; i8, i16, i32, i64, i128, u8, u16, u32, u64, u128
                );
                format!("{converted} {:?}", self as f64)
            }
        }
    };
}

macro_rules! host_arithmetic_tests {
    ($($test:ident: $t:ty),* $(,)?) => {
        $(
            #[test]
            fn $test() {
                host_arithmetic::<$t>();
            }
        )*
    };
}

macro_rules! trap_tests {
    ($($test:ident: $t:ty),* $(,)?) => {
        $(
            #[test]
            fn $test() {
                domain_traps::<$t>();
            }
        )*
    };
}

macro_rules! native_fixed_tests {
    ($($test:ident: $t:ty),* $(,)?) => {
        $(
            #[cfg(not(target_family = "wasm"))]
            #[test]
            fn $test() {
                native_fixed::<$t>();
            }
        )*
    };
}

const CHECKED_NAMES: [(&str, &str); 10] = [
    ("Int8", "checked_int8"),
    ("Int16", "checked_int16"),
    ("Int32", "checked_int32"),
    ("Int", "checked_int"),
    ("Int128", "checked_int128"),
    ("Uint8", "checked_uint8"),
    ("Uint16", "checked_uint16"),
    ("Uint32", "checked_uint32"),
    ("Uint64", "checked_uint64"),
    ("Uint128", "checked_uint128"),
];

#[derive(Debug, serde::Deserialize)]
#[serde(untagged)]
enum Expected {
    Int(i64),
    Bool(bool),
}

impl fmt::Display for Expected {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(value) => value.fmt(formatter),
            Self::Bool(value) => value.fmt(formatter),
        }
    }
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    operation: String,
    arguments: Vec<i64>,
    expected: Expected,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Vectors {
    schema: u32,
    counts: BTreeMap<String, usize>,
    cases: Vec<Case>,
}

/// One fixed-width domain as the host computes it. Every expectation below
/// comes from the host's own integer types, not from the compiler.
trait Domain: Copy + fmt::Display + PartialOrd + Ord + 'static {
    const NAME: &'static str;
    const SIGNED: bool;
    const BITS: u32;
    fn samples() -> Vec<Self>;
    fn arithmetic(self, other: Self) -> String;
    /// The negation and absolute-value families, on a signed domain.
    fn signed(self) -> Option<String>;
    /// `wrapping_div` and `saturating_div`, on a signed domain and a nonzero divisor.
    fn division(self, other: Self) -> Option<String>;
    fn plain(self, other: Self) -> [Option<Self>; 5];
    fn shifted(self, count: i64) -> (Option<Self>, Option<Self>);
    fn conversions(self) -> String;
    /// `&`, `|`, `^` and `~`.
    fn bits(self, other: Self) -> [Self; 4];
    fn negative(self) -> bool;
    fn magnitude(self) -> u128;
    fn ones(self) -> u32;
}

domain!(i8, "Int8", signed);

domain!(i16, "Int16", signed);

domain!(i32, "Int32", signed);

domain!(i64, "Int", signed);

domain!(i128, "Int128", signed);

domain!(u8, "Uint8", unsigned);

domain!(u16, "Uint16", unsigned);

domain!(u32, "Uint32", unsigned);

domain!(u64, "Uint64", unsigned);

domain!(u128, "Uint128", unsigned);

host_arithmetic_tests! {
    int8_matches_host_arithmetic_at_every_boundary_on_every_backend: i8,
    int16_matches_host_arithmetic_at_every_boundary_on_every_backend: i16,
    int32_matches_host_arithmetic_at_every_boundary_on_every_backend: i32,
    int_matches_host_arithmetic_at_every_boundary_on_every_backend: i64,
    int128_matches_host_arithmetic_at_every_boundary_on_every_backend: i128,
    uint8_matches_host_arithmetic_at_every_boundary_on_every_backend: u8,
    uint16_matches_host_arithmetic_at_every_boundary_on_every_backend: u16,
    uint32_matches_host_arithmetic_at_every_boundary_on_every_backend: u32,
    uint64_matches_host_arithmetic_at_every_boundary_on_every_backend: u64,
    uint128_matches_host_arithmetic_at_every_boundary_on_every_backend: u128,
}

trap_tests! {
    int8_traps_alike_on_every_backend: i8,
    int16_traps_alike_on_every_backend: i16,
    int32_traps_alike_on_every_backend: i32,
    int_traps_alike_on_every_backend: i64,
    int128_traps_alike_on_every_backend: i128,
    uint8_traps_alike_on_every_backend: u8,
    uint16_traps_alike_on_every_backend: u16,
    uint32_traps_alike_on_every_backend: u32,
    uint64_traps_alike_on_every_backend: u64,
    uint128_traps_alike_on_every_backend: u128,
}

native_fixed_tests! {
    int8_is_a_complete_native_domain: i8,
    int16_is_a_complete_native_domain: i16,
    int32_is_a_complete_native_domain: i32,
    uint8_is_a_complete_native_domain: u8,
    uint16_is_a_complete_native_domain: u16,
    uint32_is_a_complete_native_domain: u32,
    uint64_is_a_complete_native_domain: u64,
}

fn vectors() -> Vectors {
    let vectors: Vectors =
        serde_json::from_str(include_str!("fixtures/scalar-oracle.json")).expect("oracle vectors");
    assert_eq!(vectors.schema, 1);
    assert_eq!(vectors.cases.len(), 828);
    assert_eq!(vectors.counts.len(), 20);
    let mut counts = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for case in &vectors.cases {
        assert!(seen.insert((&case.operation, &case.arguments)));
        *counts.entry(case.operation.clone()).or_default() += 1usize;
    }
    assert_eq!(counts, vectors.counts);
    vectors
}

fn source(vectors: &Vectors) -> String {
    let mut calls = String::new();
    for case in &vectors.cases {
        let arguments = case
            .arguments
            .iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        calls.push_str(&format!(
            "    print(\"{{{}({arguments})}}\")\n",
            case.operation
        ));
    }
    include_str!("fixtures/embedded/templates/scalar_oracle/program-01.wzi")
        .replace("$CALLS", calls.trim_end())
}

fn checked(source: &str) -> (Vec<project::ModuleData>, wizc::check::Checked) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    assert!(
        modules
            .iter()
            .all(|module| module.syntax_diagnostics().is_empty())
    );
    let checked = project::check_modules(&modules, 0).unwrap();
    for tables in checked.module_tables() {
        assert!(tables.diagnostics.is_empty(), "{:?}", tables.diagnostics);
    }
    (modules, checked)
}

fn compare(vectors: &Vectors, output: &[u8], backend: &str) {
    let output = std::str::from_utf8(output).expect("scalar output is UTF-8");
    let lines: Vec<_> = output.lines().collect();
    assert_eq!(lines.len(), vectors.cases.len(), "{backend} output length");
    for (case, line) in vectors.cases.iter().zip(lines) {
        assert_eq!(line, case.expected.to_string(), "{backend}: {case:?}");
    }
    let expected: String = vectors
        .cases
        .iter()
        .map(|case| format!("{}\n", case.expected))
        .collect();
    assert_eq!(output, expected, "{backend} exact output");
}

fn shown<T: fmt::Display>(value: Option<T>) -> String {
    match value {
        Some(value) => format!("Some({value})"),
        None => "None".to_string(),
    }
}

/// The probe program for one domain, and the lines it must print, at every
/// pair of boundary samples.
fn domain_probe<T: Domain>() -> (String, String) {
    let name = T::NAME;
    let conversions: Vec<String> = CHECKED_NAMES
        .iter()
        .filter(|(target, _)| *target != name)
        .map(|(_, checked)| format!("{{a.{checked}()}}"))
        .collect();
    let signed = if T::SIGNED {
        include_str!("fixtures/embedded/templates/scalar_oracle/fixed_width_signed-01.wzi")
    } else {
        ""
    };
    let mut calls = String::new();
    let mut expected = String::new();
    let samples = T::samples();
    for &a in &samples {
        calls.push_str(&format!("    convert({a})\n"));
        expected.push_str(&a.conversions());
        expected.push('\n');
        if let Some(line) = a.signed() {
            calls.push_str(&format!("    signed({a})\n"));
            expected.push_str(&line);
            expected.push('\n');
        }
        for count in [-1, 0, 1, i64::from(T::BITS) - 1, i64::from(T::BITS), 200] {
            calls.push_str(&format!("    shift({a}, {count})\n"));
            let (left, right) = a.shifted(count);
            expected.push_str(&format!("{} {}\n", shown(left), shown(right)));
            if let (Some(left), Some(right)) = (left, right) {
                calls.push_str(&format!("    shift_ops({a}, {count})\n"));
                expected.push_str(&format!("{left} {right}\n"));
            }
        }
        for &b in &samples {
            calls.push_str(&format!("    arithmetic({a}, {b})\n"));
            expected.push_str(&a.arithmetic(b));
            expected.push('\n');
            if let Some(line) = a.division(b) {
                calls.push_str(&format!("    division({a}, {b})\n"));
                expected.push_str(&line);
                expected.push('\n');
            }
            for (answer, probe) in a
                .plain(b)
                .into_iter()
                .zip(["plus", "minus", "times", "over", "modulo"])
            {
                if let Some(answer) = answer {
                    calls.push_str(&format!("    {probe}({a}, {b})\n"));
                    expected.push_str(&format!("{answer}\n"));
                }
            }
        }
    }
    let program = include_str!("fixtures/embedded/templates/scalar_oracle/fixed_width-01.wzi")
        .replace("$SIGNED", signed)
        .replace("$CONVERSIONS", &conversions.join(" "))
        .replace("$CALLS", calls.trim_end())
        .replace("$TYPE", name);
    (program, expected)
}

fn host_arithmetic<T: Domain>() {
    let (program, expected) = domain_probe::<T>();
    backends::assert_everywhere(&program, &expected, None);
}

/// One binding per declaration, then a `print` of `expression` that traps.
fn traps(declarations: &[String], expression: &str, message: &str) {
    let source = include_str!("fixtures/embedded/templates/scalar_oracle/trap-01.wzi")
        .replace("$DECLARATIONS", &declarations.join("\n    "))
        .replace("$EXPRESSION", expression);
    backends::traps_everywhere(&source, message, 2 + declarations.len());
}

fn domain_traps<T: Domain>() {
    let name = T::NAME;
    let samples = T::samples();
    let (min, max) = (samples[0], samples[samples.len() - 1]);
    let bind =
        |binding: &str, value: &dyn std::fmt::Display| format!("let {binding}: {name} = {value}");
    let one = bind("one", &1);
    traps(
        &[bind("a", &max), one.clone()],
        "a + one",
        &format!("{name} overflow in `+`"),
    );
    traps(
        &[bind("a", &min), one.clone()],
        "a - one",
        &format!("{name} overflow in `-`"),
    );
    traps(
        &[bind("a", &max), bind("two", &2)],
        "a * two",
        &format!("{name} overflow in `*`"),
    );
    traps(
        &[one.clone(), bind("zero", &0)],
        "one / zero",
        "division by zero",
    );
    traps(
        &[one.clone(), bind("zero", &0)],
        "one % zero",
        "modulo by zero",
    );
    traps(
        &[one.clone(), format!("let count = {}", T::BITS)],
        "one << count",
        &format!("shift count {} is outside 0..{}", T::BITS, T::BITS - 1),
    );
    traps(
        &[one.clone(), "let count = -1".to_string()],
        "one >> count",
        &format!("shift count -1 is outside 0..{}", T::BITS - 1),
    );
    if T::SIGNED {
        traps(
            &[bind("a", &min), bind("b", &-1)],
            "a / b",
            &format!("{name} overflow in `/`"),
        );
        traps(
            &[bind("a", &min)],
            "-a",
            &format!("{name} overflow in negation"),
        );
        traps(
            &[bind("a", &min)],
            "a.abs()",
            &format!("{name} overflow in `abs`"),
        );
    }
    let (wide, wide_max) = if name == "Uint128" {
        ("Int128", "-1".to_string())
    } else {
        ("Uint128", u128::MAX.to_string())
    };
    traps(
        &[format!("let wide: {wide} = {wide_max}")],
        &format!("{name}(wide)"),
        &format!("{wide} value {wide_max} does not fit in {name}"),
    );
}

/// Fixed widths of at most 64 bits are complete native functions; a result
/// outside the domain, a zero divisor or a count outside the width returns the
/// instruction to the VM rather than an answer.
#[cfg(not(target_family = "wasm"))]
fn native_fixed<T: Domain>() {
    use wizc::native::{NativeOutcome, NativeProgram, NativeValue};
    use wizc::numeric::{Exact, FixedInt, IntKind};

    let source = include_str!("fixtures/embedded/templates/scalar_oracle/native_fixed-01.wzi")
        .replace("$TYPE", T::NAME);
    let (modules, checked) = checked(&source);
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).expect("executable fixed-width functions");
    let native = NativeProgram::compile(&program).expect("native fixed-width functions");
    let kind = IntKind::named(T::NAME).expect("a fixed-width domain");
    let value = |value: T| {
        NativeValue::Fixed(
            FixedInt::from_exact(kind, Exact::new(value.negative(), value.magnitude()))
                .expect("a value of the domain"),
        )
    };
    let body = |name: &str| {
        let index = program
            .bodies()
            .iter()
            .position(|body| body.name == name)
            .expect("a probe body");
        let body = vm::code::BodyId(index as u32);
        assert!(native.supports(body), "complete native lowering: {name}");
        body
    };
    let run = |name: &str, arguments: &[NativeValue]| native.run_scalar(body(name), arguments);
    let samples = T::samples();
    for &a in &samples {
        for &b in &samples {
            let plain = a.plain(b);
            for (index, name) in ["add", "subtract", "multiply", "divide", "remainder"]
                .into_iter()
                .enumerate()
            {
                let outcome = run(name, &[value(a), value(b)]);
                match plain[index] {
                    Some(answer) => assert_eq!(
                        outcome,
                        Ok(NativeOutcome::Returned(value(answer))),
                        "{name}({a}, {b})"
                    ),
                    None => assert!(outcome.is_err(), "{name}({a}, {b}) returns to the VM"),
                }
            }
            for (answer, name) in a
                .bits(b)
                .into_iter()
                .zip(["and_bits", "or_bits", "xor_bits", "not_bits"])
            {
                assert_eq!(
                    run(name, &[value(a), value(b)]),
                    Ok(NativeOutcome::Returned(value(answer))),
                    "{name}({a}, {b})"
                );
            }
            assert_eq!(
                run("less", &[value(a), value(b)]),
                Ok(NativeOutcome::Returned(NativeValue::Bool(a < b))),
                "{a} < {b}"
            );
            assert_eq!(
                run("ones", &[value(a), value(b)]),
                Ok(NativeOutcome::Returned(NativeValue::Int(i64::from(
                    a.ones()
                )))),
                "{a}.count_ones()"
            );
        }
        for count in [-1, 0, 1, i64::from(T::BITS) - 1, i64::from(T::BITS)] {
            let (left, right) = a.shifted(count);
            for (answer, name) in [(left, "left"), (right, "right")] {
                let outcome = run(name, &[value(a), NativeValue::Int(count)]);
                match answer {
                    Some(answer) => assert_eq!(
                        outcome,
                        Ok(NativeOutcome::Returned(value(answer))),
                        "{name}({a}, {count})"
                    ),
                    None => assert!(outcome.is_err(), "{name}({a}, {count}) returns to the VM"),
                }
            }
        }
    }
}

#[test]
fn tree_and_vm_match_independent_integer_vectors() {
    let vectors = vectors();
    let (modules, checked) = checked(&source(&vectors));
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut tree = Vec::new();
    interp::run_main(
        &checked,
        &units,
        Vec::new(),
        interp::eval::TEST_SEED,
        &mut tree,
    )
    .expect("tree scalar execution");
    compare(&vectors, &tree, "tree");
    let mut output = Vec::new();
    vm::run_main(
        &checked,
        &units,
        Vec::new(),
        interp::eval::TEST_SEED,
        &mut output,
    )
    .expect("VM scalar execution");
    compare(&vectors, &output, "VM");
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn complete_native_functions_match_independent_integer_vectors() {
    use wizc::native::{NativeOutcome, NativeProgram, NativeValue};

    let vectors = vectors();
    let (modules, checked) = checked(&source(&vectors));
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).expect("executable scalar program");
    let native = NativeProgram::compile(&program).expect("native scalar program");
    let mut bodies = BTreeMap::new();
    for operation in vectors.counts.keys() {
        let matches: Vec<_> = program
            .bodies()
            .iter()
            .enumerate()
            .filter(|(_, body)| &body.name == operation)
            .map(|(index, _)| vm::code::BodyId(index as u32))
            .collect();
        assert_eq!(matches.len(), 1, "unique body for {operation}");
        let body = matches[0];
        assert!(
            native.supports(body),
            "complete native lowering: {operation}"
        );
        bodies.insert(operation, body);
    }
    for case in &vectors.cases {
        let arguments: Vec<_> = case
            .arguments
            .iter()
            .copied()
            .map(NativeValue::Int)
            .collect();
        let expected = match case.expected {
            Expected::Int(value) => NativeValue::Int(value),
            Expected::Bool(value) => NativeValue::Bool(value),
        };
        assert_eq!(
            native.run_scalar(bodies[&case.operation], &arguments),
            Ok(NativeOutcome::Returned(expected)),
            "{case:?}"
        );
    }
}

/// The bit operators on `Int` compile into complete native functions, and
/// the native answers are the host's.
#[cfg(not(target_family = "wasm"))]
#[test]
fn int_bit_operators_are_complete_native_functions_with_host_answers() {
    use wizc::native::{NativeOutcome, NativeProgram, NativeValue};

    let source = include_str!(
        "fixtures/embedded/programs/scalar_oracle/int_bit_operators_are_complete_native_functions-01.wzi"
    );
    let (modules, checked) = checked(source);
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).expect("executable bit operators");
    let native = NativeProgram::compile(&program).expect("native bit operators");
    let body = |name: &str| {
        let index = program
            .bodies()
            .iter()
            .position(|body| body.name == name)
            .expect("a probe body");
        let body = vm::code::BodyId(index as u32);
        assert!(native.supports(body), "complete native lowering: {name}");
        body
    };
    let samples = [
        i64::MIN,
        i64::MIN + 1,
        -2,
        -1,
        0,
        1,
        2,
        0x5555,
        i64::MAX - 1,
        i64::MAX,
    ];
    let run = |name: &str, a: i64, b: i64| {
        native.run_scalar(body(name), &[NativeValue::Int(a), NativeValue::Int(b)])
    };
    for a in samples {
        for b in samples {
            for (name, expected) in [("and_bits", a & b), ("or_bits", a | b), ("xor_bits", a ^ b)] {
                assert_eq!(
                    run(name, a, b),
                    Ok(NativeOutcome::Returned(NativeValue::Int(expected))),
                    "{name}({a}, {b})"
                );
            }
        }
        assert_eq!(
            run("not_bits", a, 0),
            Ok(NativeOutcome::Returned(NativeValue::Int(!a)))
        );
        assert_eq!(
            run("ones", a, 0),
            Ok(NativeOutcome::Returned(NativeValue::Int(i64::from(
                a.count_ones()
            ))))
        );
        for count in 0..64 {
            assert_eq!(
                run("left", a, count),
                Ok(NativeOutcome::Returned(NativeValue::Int(a << count))),
                "{a} << {count}"
            );
            assert_eq!(
                run("right", a, count),
                Ok(NativeOutcome::Returned(NativeValue::Int(a >> count))),
                "{a} >> {count}"
            );
        }
    }
}

/// Fixed-width values live in every place an `Int` does: fields, payloads,
/// patterns, map keys, set elements, sorted lists, generic arguments,
/// closures, heaps, options and format specs.
#[test]
fn fixed_width_values_move_like_int_on_every_backend() {
    backends::assert_everywhere(
        include_str!(
            "fixtures/embedded/programs/scalar_oracle/fixed_width_values_move_like_int-01.wzi"
        ),
        "Pixel(red: 255, green: 128, blue: 0) Pixel(red: 127, green: 128, blue: 0) false ffffffff\n\
         [3: 2, 1: 1, 255: 1] [3, 1, 255]\n\
         Set([-170141183460469231731687303715884105728]) false\n\
         [-32768, 0, 300, 32767] 32767 18446744073709551615\n\
         [8, 16, 24]\n\
         negative small 7 largest large ff missing\n\
         258 -1 BEEF 1,234,567 00000042\n\
         Some(2) [Desc(9), Desc(1)]\n\
         -1 Some(7)\n",
        None,
    );
}

/// 128-bit pattern constants and compound results are values, not scalar slots.
#[test]
fn wide_integers_match_and_update_in_place_on_every_backend() {
    backends::assert_everywhere(
        include_str!(
            "fixtures/embedded/programs/scalar_oracle/wide_integers_match_and_update_in_place-01.wzi"
        ),
        "zero negative small large\n\
         340282366920938463463374607431768211455\n\
         340282366920938463463374607431768211454\n",
        None,
    );
}

/// A module-level value computes in its annotated domain when it is first
/// read, and traps there like any other arithmetic.
#[test]
fn module_values_compute_in_their_domain_on_every_backend() {
    backends::assert_everywhere(
        include_str!(
            "fixtures/embedded/programs/scalar_oracle/module_values_compute_in_their_domain-01.wzi"
        ),
        "255 -170141183460469231731687303715884105728 15\n",
        None,
    );
    backends::traps_everywhere(
        include_str!(
            "fixtures/embedded/programs/scalar_oracle/module_values_compute_in_their_domain-02.wzi"
        ),
        "Uint8 overflow in `+`",
        1,
    );
}
