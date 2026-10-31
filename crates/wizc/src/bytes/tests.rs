use super::*;

#[test]
fn every_target_round_trips_in_both_orders_against_host_encodings() {
    let value = 0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10u128;
    for target in ENCODED {
        for &endian in orders(target) {
            let bytes = encode(target, endian, value);
            let host = match (target, endian) {
                (Target::Int(IntKind::I8), _) => (value as i8).to_le_bytes().to_vec(),
                (Target::Int(IntKind::I16), Endian::Little) => {
                    (value as u16).to_le_bytes().to_vec()
                }
                (Target::Int(IntKind::I16), Endian::Big) => (value as u16).to_be_bytes().to_vec(),
                (Target::Int(IntKind::U16), Endian::Little) => {
                    (value as u16).to_le_bytes().to_vec()
                }
                (Target::Int(IntKind::U16), Endian::Big) => (value as u16).to_be_bytes().to_vec(),
                (
                    Target::Int(IntKind::I32 | IntKind::U32) | Target::Raw(FloatKind::F32),
                    Endian::Little,
                ) => (value as u32).to_le_bytes().to_vec(),
                (
                    Target::Int(IntKind::I32 | IntKind::U32) | Target::Raw(FloatKind::F32),
                    Endian::Big,
                ) => (value as u32).to_be_bytes().to_vec(),
                (
                    Target::Int(IntKind::I64 | IntKind::U64) | Target::Raw(FloatKind::F64),
                    Endian::Little,
                ) => (value as u64).to_le_bytes().to_vec(),
                (
                    Target::Int(IntKind::I64 | IntKind::U64) | Target::Raw(FloatKind::F64),
                    Endian::Big,
                ) => (value as u64).to_be_bytes().to_vec(),
                (_, Endian::Little) => value.to_le_bytes().to_vec(),
                (_, Endian::Big) => value.to_be_bytes().to_vec(),
            };
            assert_eq!(bytes, host, "{}", name(Operation::Write, target, endian));
            let bits = match decode(target, endian, &bytes) {
                Encoded::Int(int) => int.bits(),
                Encoded::Raw(raw) => u128::from(raw.bits()),
            };
            let mask = if width(target) == 16 {
                u128::MAX
            } else {
                (1u128 << (8 * width(target))) - 1
            };
            assert_eq!(
                bits,
                value & mask,
                "{}",
                name(Operation::Read, target, endian)
            );
        }
    }
}

#[test]
fn a_signed_read_sign_extends_and_a_nan_payload_survives() {
    let Encoded::Int(int) = decode(Target::Int(IntKind::I16), Endian::Big, &[0xff, 0xfe]) else {
        panic!("an integer")
    };
    assert_eq!(int.to_string(), "-2");
    let payload = 0x7fa0_0001u128;
    let bytes = encode(Target::Raw(FloatKind::F32), Endian::Little, payload);
    let Encoded::Raw(raw) = decode(Target::Raw(FloatKind::F32), Endian::Little, &bytes) else {
        panic!("a raw float")
    };
    assert_eq!(u128::from(raw.bits()), payload);
}

#[test]
fn names_carry_the_width_and_an_order_only_beyond_one_byte() {
    assert_eq!(
        name(Operation::Read, Target::Int(IntKind::U16), Endian::Big),
        "read_uint16_be"
    );
    assert_eq!(
        name(Operation::Write, Target::Int(IntKind::I8), Endian::Little),
        "write_int8"
    );
    assert_eq!(
        name(Operation::Push, Target::Int(IntKind::I64), Endian::Little),
        "push_int64_le"
    );
    assert_eq!(
        name(Operation::Read, Target::Raw(FloatKind::F64), Endian::Big),
        "read_float64_be"
    );
    assert_eq!(orders(Target::Int(IntKind::I8)), [Endian::Little]);
}
