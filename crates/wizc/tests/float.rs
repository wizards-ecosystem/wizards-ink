#[path = "support/backends.rs"]
mod backends;

use std::fmt::Write as _;

use wizc::interp;
use wizc::project;
use wizc::vm;

/// Quiet and signalling NaNs with payloads and either sign, both infinities and zeros, a subnormal, and plain numbers.
const SINGLES: [u32; 10] = [
    0x7fc0_0001,
    0xffc0_1234,
    0x7f80_0001,
    0x7f80_0000,
    0xff80_0000,
    0x8000_0000,
    0x0000_0000,
    0x0000_0001,
    0x3f80_0000,
    0xc049_0fdb,
];

type Run = (String, String);

fn both(source: &str) -> (Run, Run) {
    let source = source.to_string();
    std::thread::spawn(move || {
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        for module in &modules {
            let diagnostics = module.syntax_diagnostics();
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        }
        let checked = project::check_modules(&modules, 0).unwrap();
        for tables in checked.module_tables() {
            let errors: Vec<_> = tables
                .diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.severity == wizc::diagnostics::Severity::Error)
                .collect();
            assert!(errors.is_empty(), "{errors:?}");
        }
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let args = vec!["main.wzi".to_string()];
        let seed = interp::eval::TEST_SEED;

        let mut walked = Vec::new();
        let walk_panic = interp::run_main(&checked, &units, args.clone(), seed, &mut walked)
            .err()
            .unwrap_or_default();
        let mut compiled = Vec::new();
        let vm_panic = vm::run_main(&checked, &units, args, seed, &mut compiled)
            .err()
            .unwrap_or_default();

        (
            (String::from_utf8(walked).expect("UTF-8 output"), walk_panic),
            (String::from_utf8(compiled).expect("UTF-8 output"), vm_panic),
        )
    })
    .join()
    .expect("the compiler thread finishes")
}

fn output(source: &str) -> String {
    let (walked, compiled) = both(source);
    assert_eq!(walked, compiled);
    assert!(walked.1.is_empty(), "{}", walked.1);
    walked.0
}

fn traps(source: &str, message: &str, line: usize) {
    let (walked, compiled) = both(source);
    assert_eq!(walked, compiled);
    assert!(walked.0.is_empty());
    assert!(
        walked.1.starts_with(&format!("panic: {message}\n")),
        "{}",
        walked.1
    );
    assert!(
        walked.1.contains(&format!("--> main.wzi:{line}:")),
        "{}",
        walked.1
    );
}

fn singles_literal() -> String {
    let values: Vec<_> = SINGLES.iter().map(|bits| format!("0x{bits:08x}")).collect();
    values.join(", ")
}

fn canonical32(value: f32) -> u32 {
    if value.is_nan() {
        0x7fc0_0000
    } else {
        value.to_bits()
    }
}

fn canonical64(value: f64) -> u64 {
    if value.is_nan() {
        0x7ff8_0000_0000_0000
    } else {
        value.to_bits()
    }
}

#[test]
fn show_is_shortest_round_trip_text() {
    assert_eq!(
        output(include_str!("fixtures/float/show_round_trips.wzi")),
        "2.0\n\
         0.25\n\
         1e300\n\
         -0.0\n\
         5e-324\n\
         1.7976931348623157e308\n\
         0.30000000000000004\n\
         9007199254740992.0\n"
    );
}

#[test]
fn parse_float_rejects_every_non_finite_spelling_and_overflow() {
    assert_eq!(
        output(include_str!("fixtures/float/parse_float.wzi")),
        "true true true true true\n"
    );
}

#[test]
fn float_arithmetic_traps_before_a_non_finite_value_exists() {
    for (source, message, line) in [
        (
            include_str!("fixtures/float/add_overflow.wzi"),
            "Float overflow in `+`",
            2,
        ),
        (
            include_str!("fixtures/float/sub_overflow.wzi"),
            "Float overflow in `-`",
            2,
        ),
        (
            include_str!("fixtures/float/mul_overflow.wzi"),
            "Float overflow in `*`",
            2,
        ),
        (
            include_str!("fixtures/float/div_overflow.wzi"),
            "Float overflow in `/`",
            2,
        ),
        (
            include_str!("fixtures/float/compound_overflow.wzi"),
            "Float overflow in `*`",
            3,
        ),
        (
            include_str!("fixtures/float/div_zero.wzi"),
            "division by zero",
            2,
        ),
        (
            include_str!("fixtures/float/rem_zero.wzi"),
            "modulo by zero",
            2,
        ),
    ] {
        traps(source, message, line);
    }
}

#[test]
fn sqrt_of_a_negative_float_traps_on_both_backends() {
    traps(
        include_str!("fixtures/float/sqrt_negative.wzi"),
        "sqrt has no real result for -1.0",
        2,
    );
}

#[test]
fn raw_float_transport_keeps_every_bit_on_every_backend() {
    let source = include_str!("fixtures/embedded/templates/float/raw_transport-01.wzi")
        .replace("$PATTERNS", &singles_literal());
    let expected = SINGLES.iter().fold(String::new(), |mut expected, bits| {
        writeln!(expected, "{bits:x} {:x}", u64::from(*bits) << 32).unwrap();
        expected
    });
    backends::assert_everywhere(&source, &expected, None);
}

/// A NaN result is the positive quiet NaN whatever the operands carried ([ADR-0157]).
#[test]
fn raw_float_arithmetic_canonicalizes_nan_on_every_backend() {
    let source = include_str!("fixtures/embedded/templates/float/raw_arithmetic-01.wzi")
        .replace("$PATTERNS", &singles_literal());
    let mut expected = String::new();
    for a in SINGLES {
        for b in SINGLES {
            let (x, y) = (f32::from_bits(a), f32::from_bits(b));
            writeln!(
                expected,
                "{:x} {:x} {:x} {:x} {:x} {:x} {:x}",
                canonical32(x + y),
                canonical32(x - y),
                canonical32(x * y),
                canonical32(x / y),
                canonical32(x % y),
                canonical32(-x),
                canonical64(f64::from(x)),
            )
            .unwrap();
            let (x, y) = (f64::from(x), f64::from_bits(u64::from(b) << 32));
            let x = if x.is_nan() {
                f64::from_bits(0x7ff8_0000_0000_0000)
            } else {
                x
            };
            writeln!(
                expected,
                "{:x} {:x} {:x} {:x} {:x} {:x} {:x}",
                canonical64(x + y),
                canonical64(x - y),
                canonical64(x * y),
                canonical64(x / y),
                canonical64(x % y),
                canonical64(-x),
                canonical32(x as f32),
            )
            .unwrap();
        }
    }
    backends::assert_everywhere(&source, &expected, None);
}

#[test]
fn raw_floats_show_their_bits_and_convert_to_float_only_when_finite() {
    backends::assert_everywhere(
        include_str!("fixtures/float/raw_show.wzi"),
        "0.1 1e30 1e-45 -0.0 inf -inf nan(0x7fc00000)\n\
         0.1 nan(0x7fc00001) nan(0x7ff8000000000001)\n\
         0.10000000149011612 0.1 inf 1e300\n\
         0.10000000149011612 Some(0.10000000149011612) None\n\
         None -0.0\n",
        None,
    );
    backends::traps_everywhere(
        include_str!("fixtures/float/raw_to_finite_nan.wzi"),
        "Float32 value nan(0x7fc00000) does not fit in Float",
        3,
    );
}

#[test]
fn a_float_conversion_panic_shows_the_value_as_show_writes_it() {
    backends::traps_everywhere(
        include_str!(
            "fixtures/embedded/programs/float/a_float_conversion_panic_shows_the_value_as_show_writes_it-01.wzi"
        ),
        "Float value 300.0 does not fit in Uint8",
        3,
    );
    backends::traps_everywhere(
        include_str!(
            "fixtures/embedded/programs/float/a_float_conversion_panic_shows_the_value_as_show_writes_it-02.wzi"
        ),
        "Float value 1e300 does not fit in Int",
        3,
    );
}

/// `total_key` gives a sort its order because the type has no `Ord`.
#[test]
fn total_keys_sort_raw_floats_in_ieee_total_order() {
    let mut expected = String::new();
    for (shown, bits) in [
        ("nan(0xffc00000)", 0xffc0_0000u32),
        ("-inf", 0xff80_0000),
        ("-1.0", 0xbf80_0000),
        ("-0.0", 0x8000_0000),
        ("0.0", 0x0000_0000),
        ("1.0", 0x3f80_0000),
        ("inf", 0x7f80_0000),
        ("nan(0x7fc00000)", 0x7fc0_0000),
    ] {
        let signed = bits as i32;
        let key = if signed < 0 {
            signed ^ i32::MAX
        } else {
            signed
        };
        writeln!(expected, "{shown} {key}").unwrap();
    }
    backends::assert_everywhere(
        include_str!("fixtures/float/raw_total_order.wzi"),
        &expected,
        None,
    );
}

/// Native code's bits are the host's, with the canonical NaN on every NaN result.
#[cfg(not(target_family = "wasm"))]
#[test]
fn raw_float_arithmetic_is_native_with_the_hosts_bits() {
    use wizc::native::{NativeOutcome, NativeProgram, NativeValue};
    use wizc::numeric::{FloatKind, RawFloat};

    for (name, kind) in [("Float32", FloatKind::F32), ("Float64", FloatKind::F64)] {
        let source = include_str!("fixtures/embedded/templates/float/native_raw-01.wzi")
            .replace("$TYPE", name);
        let (modules, checked) = backends::checked(&source);
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = vm::compile(&checked, &units).expect("executable raw float functions");
        let native = NativeProgram::compile(&program).expect("native raw float functions");
        let run = |probe: &str, left: u32, right: u32| {
            let index = program
                .bodies()
                .iter()
                .position(|body| body.name == probe)
                .expect("a probe body");
            let body = wizc::vm::code::BodyId(index as u32);
            assert!(native.supports(body), "complete native lowering: {probe}");
            let raw = |bits: u32| match kind {
                FloatKind::F32 => RawFloat::from_bits(kind, u64::from(bits)),
                FloatKind::F64 => RawFloat::from_bits(kind, u64::from(bits) << 32),
            };
            match native.run_scalar(
                body,
                &[NativeValue::Raw(raw(left)), NativeValue::Raw(raw(right))],
            ) {
                Ok(NativeOutcome::Returned(NativeValue::Raw(value))) => value.bits(),
                other => panic!("{probe}: {other:?}"),
            }
        };
        for a in SINGLES {
            for b in SINGLES {
                let expected: [u64; 5] = match kind {
                    FloatKind::F32 => {
                        let (x, y) = (f32::from_bits(a), f32::from_bits(b));
                        [x + y, x - y, x * y, x / y, -x].map(|value| u64::from(canonical32(value)))
                    }
                    FloatKind::F64 => {
                        let x = f64::from_bits(u64::from(a) << 32);
                        let y = f64::from_bits(u64::from(b) << 32);
                        [x + y, x - y, x * y, x / y, -x].map(canonical64)
                    }
                };
                for (probe, expected) in ["add", "subtract", "multiply", "divide", "negate"]
                    .into_iter()
                    .zip(expected)
                {
                    assert_eq!(run(probe, a, b), expected, "{name} {probe}({a:x}, {b:x})");
                }
            }
        }
    }
}
