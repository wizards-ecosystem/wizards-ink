use super::*;

/// Each domain's bounds, written from its width alone.
fn bounds(kind: IntKind) -> (i128, u128) {
    let bits = kind.bits();
    if kind.is_signed() {
        (-1i128 << (bits - 1), (1u128 << (bits - 1)) - 1)
    } else if bits == 128 {
        (0, u128::MAX)
    } else {
        (0, (1u128 << bits) - 1)
    }
}

fn exact(value: i128) -> Exact {
    Exact::new(value < 0, value.unsigned_abs())
}

fn int(kind: IntKind, value: i128) -> FixedInt {
    FixedInt::from_exact(kind, exact(value)).expect("a value of the domain")
}

#[test]
fn every_domain_holds_exactly_its_bounds() {
    for kind in IntKind::ALL {
        let (low, high) = bounds(kind);
        assert_eq!(kind.min().exact(), exact(low), "{kind:?}");
        assert_eq!(kind.max().exact(), Exact::new(false, high), "{kind:?}");
        assert!(Exact::new(false, high).fits(kind));
        assert!(exact(low).fits(kind));
        if high < u128::MAX {
            assert!(!Exact::new(false, high + 1).fits(kind), "{kind:?}");
        }
        if low < 0 {
            let below = Exact::new(true, low.unsigned_abs() + 1);
            assert!(!below.fits(kind), "{kind:?}");
        } else {
            assert!(!Exact::new(true, 1).fits(kind), "{kind:?}");
        }
    }
}

#[test]
fn literals_parse_exact_magnitudes_in_three_radixes() {
    assert_eq!(
        Exact::parse("340282366920938463463374607431768211455"),
        Ok(Exact::new(false, u128::MAX))
    );
    assert_eq!(
        Exact::parse("340282366920938463463374607431768211456"),
        Err(LiteralError::TooLarge)
    );
    assert_eq!(Exact::parse("0xff"), Ok(Exact::new(false, 255)));
    assert_eq!(Exact::parse("0xFF_FF"), Ok(Exact::new(false, 65535)));
    assert_eq!(Exact::parse("0b1010_0101"), Ok(Exact::new(false, 165)));
    assert_eq!(Exact::parse("1_000_000"), Ok(Exact::new(false, 1_000_000)));
    assert_eq!(Exact::parse("0x"), Err(LiteralError::Malformed));
    assert_eq!(Exact::parse("0b"), Err(LiteralError::Malformed));
    assert_eq!(Exact::parse("0b102"), Err(LiteralError::Malformed));
    assert_eq!(Exact::parse("0xfg"), Err(LiteralError::Malformed));
    let minimum = Exact::parse("170141183460469231731687303715884105728")
        .unwrap()
        .negated();
    assert!(minimum.fits(IntKind::I128));
    assert!(!minimum.negated().fits(IntKind::I128));
    assert_eq!(Exact::new(true, 0), Exact::new(false, 0));
}

#[test]
fn ordinary_arithmetic_answers_only_inside_the_domain() {
    for kind in IntKind::ALL {
        let (low, high) = bounds(kind);
        let max = kind.max();
        let min = kind.min();
        let one = int(kind, 1);
        let zero = int(kind, 0);
        assert_eq!(max.checked_add(one), None, "{kind:?}");
        assert_eq!(min.checked_sub(one), None, "{kind:?}");
        assert_eq!(
            max.checked_sub(one).map(FixedInt::exact),
            Some(Exact::new(false, high - 1))
        );
        assert_eq!(max.checked_mul(one), Some(max));
        assert_eq!(max.checked_mul(int(kind, 2)), None);
        assert_eq!(one.divide(zero), Err(IntFault::DivideByZero));
        assert_eq!(one.remainder(zero), Err(IntFault::DivideByZero));
        assert_eq!(min.remainder(max), min.remainder(max));
        if kind.is_signed() {
            let minus_one = int(kind, -1);
            assert_eq!(min.divide(minus_one), Err(IntFault::Overflow), "{kind:?}");
            assert_eq!(min.remainder(minus_one), Ok(zero), "{kind:?}");
            assert_eq!(min.checked_neg(), None);
            assert_eq!(min.checked_abs(), None);
            assert_eq!(max.checked_neg().map(FixedInt::exact), Some(exact(low + 1)));
            assert_eq!(int(kind, -7).divide(int(kind, 2)), Ok(int(kind, -3)));
            assert_eq!(int(kind, -7).remainder(int(kind, 2)), Ok(int(kind, -1)));
            assert_eq!(min.checked_mul(minus_one), None);
            assert_eq!(min.checked_add(max), Some(minus_one));
        } else {
            assert_eq!(one.checked_neg(), None);
            assert_eq!(zero.checked_neg(), Some(zero));
            assert_eq!(zero.checked_sub(one), None);
            assert_eq!(
                max.divide(int(kind, 2)).map(FixedInt::exact),
                Ok(Exact::new(false, high / 2))
            );
        }
    }
}

#[test]
fn wrapping_is_arithmetic_modulo_the_width() {
    for kind in IntKind::ALL {
        let (low, high) = bounds(kind);
        let one = int(kind, 1);
        assert_eq!(kind.max().wrapping_add(one), kind.min(), "{kind:?}");
        assert_eq!(kind.min().wrapping_sub(one), kind.max(), "{kind:?}");
        let two = int(kind, 2);
        let doubled = kind.max().wrapping_mul(two);
        if kind.is_signed() {
            assert_eq!(doubled, int(kind, -2), "{kind:?}");
            assert_eq!(kind.min().wrapping_neg(), kind.min());
            assert_eq!(kind.min().wrapping_abs(), kind.min());
            assert_eq!(kind.min().wrapping_div(int(kind, -1)), Ok(kind.min()));
            assert_eq!(kind.max().wrapping_neg().exact(), exact(low + 1));
        } else {
            assert_eq!(doubled.exact(), Exact::new(false, high - 1), "{kind:?}");
            assert_eq!(one.wrapping_neg(), kind.max());
        }
    }
}

#[test]
fn saturation_stops_at_the_nearer_bound() {
    for kind in IntKind::ALL {
        let one = int(kind, 1);
        let two = int(kind, 2);
        assert_eq!(kind.max().saturating_add(one), kind.max());
        assert_eq!(kind.min().saturating_sub(one), kind.min());
        assert_eq!(kind.max().saturating_mul(two), kind.max());
        assert_eq!(int(kind, 1).saturating_add(one), two);
        if kind.is_signed() {
            let minus_one = int(kind, -1);
            assert_eq!(kind.min().saturating_add(minus_one), kind.min());
            assert_eq!(kind.max().saturating_sub(minus_one), kind.max());
            assert_eq!(kind.min().saturating_mul(two), kind.min());
            assert_eq!(kind.min().saturating_mul(minus_one), kind.max());
            assert_eq!(kind.min().saturating_neg(), kind.max());
            assert_eq!(kind.min().saturating_abs(), kind.max());
            assert_eq!(kind.min().saturating_div(minus_one), Ok(kind.max()));
            assert_eq!(
                kind.min().saturating_div(int(kind, 0)),
                Err(IntFault::DivideByZero)
            );
        } else {
            assert_eq!(int(kind, 0).saturating_sub(one), kind.min());
        }
    }
}

#[test]
fn shifts_discard_bits_and_refuse_counts_outside_the_width() {
    for kind in IntKind::ALL {
        let bits = i64::from(kind.bits());
        let one = int(kind, 1);
        let top = one.shift_left(bits - 1).unwrap();
        assert_eq!(top.bits(), 1u128 << (bits - 1), "{kind:?}");
        assert_eq!(top.shift_left(1), Some(int(kind, 0)));
        assert_eq!(one.shift_left(bits), None);
        assert_eq!(one.shift_left(-1), None);
        assert_eq!(one.shift_right(bits), None);
        assert_eq!(one.shift_right(-1), None);
        if kind.is_signed() {
            assert_eq!(top, kind.min());
            assert_eq!(kind.min().shift_right(bits - 1), Some(int(kind, -1)));
            assert_eq!(int(kind, -2).shift_right(1), Some(int(kind, -1)));
        } else {
            assert_eq!(kind.max().shift_right(bits - 1), Some(one));
        }
        assert_eq!(kind.max().shift_left(0), Some(kind.max()));
    }
    assert_eq!(
        shift_message(IntKind::U8, 8),
        "shift count 8 is outside 0..7"
    );
    assert_eq!(
        shift_message(IntKind::I64, 64),
        "shift count 64 is outside 0..63"
    );
}

#[test]
fn bit_operations_act_on_the_pattern() {
    let a = int(IntKind::U8, 0b1100_1010);
    let b = int(IntKind::U8, 0b1010_0110);
    assert_eq!(a.bit_and(b), int(IntKind::U8, 0b1000_0010));
    assert_eq!(a.bit_or(b), int(IntKind::U8, 0b1110_1110));
    assert_eq!(a.bit_xor(b), int(IntKind::U8, 0b0110_1100));
    assert_eq!(a.bit_not(), int(IntKind::U8, 0b0011_0101));
    for kind in IntKind::ALL {
        let zero = int(kind, 0);
        if kind.is_signed() {
            assert_eq!(zero.bit_not(), int(kind, -1));
        } else {
            assert_eq!(zero.bit_not(), kind.max());
        }
    }
}

#[test]
fn conversions_check_without_narrowing_first() {
    let big = int(IntKind::U16, 300);
    assert_eq!(big.convert(IntKind::U8), None);
    let negative = int(IntKind::I8, -1);
    assert_eq!(negative.convert(IntKind::U64), None);
    assert_eq!(IntKind::U128.max().convert(IntKind::I128), None);
    for from in IntKind::ALL {
        for to in IntKind::ALL {
            let (low, high) = bounds(to);
            for candidate in [from.min(), from.max(), int(from, 0)] {
                let value = candidate.exact();
                let inside = if value.is_negative() {
                    low < 0 && value.magnitude() <= low.unsigned_abs()
                } else {
                    value.magnitude() <= high
                };
                assert_eq!(
                    candidate.convert(to).is_some(),
                    inside,
                    "{from:?} -> {to:?}"
                );
            }
        }
    }
}

#[expect(clippy::float_cmp, reason = "these conversions have one exact answer")]
#[test]
fn floats_truncate_toward_zero_into_integers() {
    assert_eq!(
        FixedInt::from_float(IntKind::U8, 255.9),
        Some(int(IntKind::U8, 255))
    );
    assert_eq!(FixedInt::from_float(IntKind::U8, 256.0), None);
    assert_eq!(
        FixedInt::from_float(IntKind::U8, -0.9),
        Some(int(IntKind::U8, 0))
    );
    assert_eq!(FixedInt::from_float(IntKind::U8, -1.0), None);
    assert_eq!(
        FixedInt::from_float(IntKind::I8, -128.5),
        Some(IntKind::I8.min())
    );
    assert_eq!(FixedInt::from_float(IntKind::I8, -129.0), None);
    assert_eq!(FixedInt::from_float(IntKind::I64, 2f64.powi(63)), None);
    assert_eq!(
        FixedInt::from_float(IntKind::U128, 3.402_823_669_209_385e38),
        None
    );
    assert_eq!(FixedInt::from_float(IntKind::U128, f64::NAN), None);
    assert_eq!(FixedInt::from_float(IntKind::I32, f64::INFINITY), None);
    assert_eq!(IntKind::U128.max().to_f64(), 2f64.powi(128));
    assert_eq!(int(IntKind::I64, (1 << 53) + 1).to_f64(), 2f64.powi(53));
}

#[test]
fn int_truncation_respects_the_rounded_64_bit_boundary() {
    let int = |value: f64| FixedInt::from_float(IntKind::I64, value).map(FixedInt::as_i64);
    assert_eq!(int(-9_223_372_036_854_777_856.0), None);
    assert_eq!(int(-9_223_372_036_854_775_808.0), Some(i64::MIN));
    assert_eq!(
        int(9_223_372_036_854_774_784.0),
        Some(9_223_372_036_854_774_784)
    );
    assert_eq!(int(9_223_372_036_854_775_808.0), None);
    assert_eq!(int(-2.75), Some(-2));
    assert_eq!(int(2.75), Some(2));
    assert_eq!(int(-0.0), Some(0));
    assert_eq!(int(f64::INFINITY), None);
    assert_eq!(int(f64::NAN), None);
}

#[test]
fn raw_float_transport_keeps_every_bit() {
    let payload = RawFloat::from_bits(FloatKind::F32, 0x7fc0_0001);
    assert_eq!(payload.bits(), 0x7fc0_0001);
    assert_eq!(payload.to_string(), "nan(0x7fc00001)");
    let negative_zero = RawFloat::from_f64(-0.0);
    assert_eq!(negative_zero.bits(), 0x8000_0000_0000_0000);
    assert_eq!(negative_zero.to_string(), "-0.0");
    let signalling = RawFloat::from_bits(FloatKind::F64, 0xfff0_0000_0000_0001);
    assert_eq!(signalling.to_string(), "nan(0xfff0000000000001)");
    assert_eq!(RawFloat::from_f32(f32::NEG_INFINITY).to_string(), "-inf");
    assert_eq!(RawFloat::from_f32(0.1).to_string(), "0.1");
    assert_eq!(RawFloat::from_f64(0.1).to_string(), "0.1");
    assert_eq!(RawFloat::from_f32(16_777_216.0).to_string(), "16777216.0");
}

#[expect(clippy::float_cmp, reason = "these conversions have one exact answer")]
#[test]
fn raw_float_arithmetic_canonicalizes_nan() {
    let payload = RawFloat::from_bits(FloatKind::F32, 0xffc0_1234);
    let one = RawFloat::from_f32(1.0);
    assert_eq!(payload.binary(FloatOp::Add, one).bits(), 0x7fc0_0000);
    assert_eq!(payload.negated().bits(), 0x7fc0_0000);
    let zero = RawFloat::from_f64(0.0);
    assert_eq!(
        zero.binary(FloatOp::Div, zero).bits(),
        0x7ff8_0000_0000_0000
    );
    assert_eq!(
        RawFloat::from_f64(1.0).binary(FloatOp::Div, zero).value(),
        f64::INFINITY
    );
    assert_eq!(
        RawFloat::from_bits(FloatKind::F64, 0x7ff0_0000_0000_0001)
            .convert(FloatKind::F32)
            .bits(),
        0x7fc0_0000
    );
    assert_eq!(
        payload.convert(FloatKind::F64).bits(),
        0x7ff8_0000_0000_0000
    );
    let third = RawFloat::from_f32(1.0).binary(FloatOp::Div, RawFloat::from_f32(3.0));
    assert_eq!(third.bits(), u64::from((1.0f32 / 3.0f32).to_bits()));
    assert_eq!(RawFloat::from_f64(-0.0).negated().bits(), 0);
    assert_eq!(
        RawFloat::from_finite(FloatKind::F32, 1e300).value(),
        f64::INFINITY
    );
    assert_eq!(RawFloat::from_finite(FloatKind::F32, 1e300).finite(), None);
}

#[test]
fn total_keys_follow_ieee_total_order() {
    let ordered = [
        0xffc0_0000u64,
        0xff80_0000,
        0xbf80_0000,
        0x8000_0001,
        0x8000_0000,
        0x0000_0000,
        0x0000_0001,
        0x3f80_0000,
        0x7f80_0000,
        0x7fc0_0000,
    ];
    let keys: Vec<_> = ordered
        .iter()
        .map(|bits| RawFloat::from_bits(FloatKind::F32, *bits).total_key())
        .collect();
    for pair in keys.windows(2) {
        assert_eq!(pair[0].compare(pair[1]), Ordering::Less, "{pair:?}");
    }
    assert_eq!(keys[5], int(IntKind::I32, 0));
    assert_eq!(keys[4], int(IntKind::I32, -1));
    let wide = RawFloat::from_f64(-1.0).total_key();
    assert_eq!(wide.kind(), IntKind::I64);
    assert!(wide.is_negative());
}

#[test]
fn a_narrow_domain_round_trips_through_one_machine_word() {
    for kind in IntKind::ALL.into_iter().filter(|kind| kind.bits() <= 64) {
        for value in [kind.min(), int(kind, 0), int(kind, 1), kind.max()] {
            assert_eq!(FixedInt::from_word(kind, value.word()), value, "{kind:?}");
        }
    }
    assert_eq!(IntKind::I8.min().word(), -128);
    assert_eq!(IntKind::U8.max().word(), 255);
    assert_eq!(IntKind::U64.max().word(), -1);
}

#[test]
fn a_population_count_counts_the_pattern_in_its_own_width() {
    for kind in IntKind::ALL {
        let bits = kind.bits();
        assert_eq!(int(kind, 0).count_ones(), 0, "{kind:?}");
        assert_eq!(
            kind.max().count_ones(),
            if kind.is_signed() { bits - 1 } else { bits }
        );
        assert_eq!(
            kind.min().count_ones(),
            u32::from(kind.is_signed()),
            "{kind:?}"
        );
        if kind.is_signed() {
            assert_eq!(int(kind, -1).count_ones(), bits, "{kind:?}");
        }
    }
    assert_eq!(int(IntKind::U8, 0b1011_0001).count_ones(), 4);
}

#[test]
fn a_power_answers_wraps_or_saturates_where_the_product_leaves_the_type() {
    for kind in IntKind::ALL {
        let (two, one) = (int(kind, 2), int(kind, 1));
        let width = u64::from(kind.bits());
        let first_overflow = if kind.is_signed() { width - 1 } else { width };
        assert_eq!(two.checked_pow(0), Some(one), "{kind:?}");
        assert!(two.checked_pow(first_overflow - 1).is_some(), "{kind:?}");
        assert_eq!(two.checked_pow(first_overflow), None, "{kind:?}");
        assert_eq!(two.saturating_pow(first_overflow), kind.max(), "{kind:?}");
        let wrapped = if kind.is_signed() {
            kind.min()
        } else {
            int(kind, 0)
        };
        assert_eq!(two.wrapping_pow(first_overflow), wrapped, "{kind:?}");
        assert_eq!(
            two.wrapping_pow(first_overflow - 1).wrapping_mul(two),
            wrapped
        );
        if kind.is_signed() {
            let minus_two = int(kind, -2);
            assert_eq!(minus_two.checked_pow(first_overflow), Some(kind.min()));
            assert_eq!(minus_two.saturating_pow(width), kind.max(), "{kind:?}");
            assert_eq!(minus_two.saturating_pow(width + 1), kind.min(), "{kind:?}");
            assert_eq!(kind.min().checked_pow(1), Some(kind.min()));
            assert_eq!(kind.min().checked_pow(2), None);
        }
    }
}
