/// BYOND's bit operators work on 24 bits, so `~0` is 16777215
pub const BIT_MASK: u32 = 0x00ff_ffff;

pub fn f32(result: f32, operands: &[f32]) -> f32 {
    let is_fresh_nan = result.is_nan() && !operands.iter().any(|operand| operand.is_nan());
    if is_fresh_nan {
        return -f32::NAN;
    }

    result
}

/// Radians from the nearest right angle, and which one that is
fn right_angle(degrees: f32) -> (f64, u8) {
    let degrees = f64::from(degrees);
    let quarters = (degrees / 90.0).round();

    ((degrees - quarters * 90.0).to_radians(), quarters.rem_euclid(4.0) as u8)
}

/// BYOND is exact at right angles, where `cos(90)` is 0
pub fn sin_cos(degrees: f32) -> (f32, f32) {
    let (radians, quarter) = right_angle(degrees);
    let (sin, cos) = radians.sin_cos();
    let (sin, cos) = match quarter {
        0 => (sin, cos),
        1 => (cos, -sin),
        2 => (-sin, -cos),
        _ => (-cos, sin),
    };

    // adding 0 turns -0 into 0
    (sin as f32 + 0.0, cos as f32 + 0.0)
}

/// `tan(90)` is `inf` and `tan(270)` is `-inf`
pub fn tan(degrees: f32) -> f32 {
    let (radians, quarter) = right_angle(degrees);
    let tan = radians.tan() as f32 + 0.0;

    match quarter {
        0 | 2 => tan,
        1 if tan == 0.0 => f32::INFINITY,
        _ if tan == 0.0 => f32::NEG_INFINITY,
        _ => -1.0 / tan,
    }
}

#[cfg(test)]
mod tests {
    use super as number;

    #[test]
    fn fresh_nan_has_the_sign_bit_set() {
        let result = number::f32(f32::from_bits(0x7FC0_0000), &[f32::INFINITY, f32::INFINITY]);

        assert!(result.is_nan());
        assert!(result.is_sign_negative());
    }

    #[test]
    fn nan_operands_keep_their_bits() {
        let operand = f32::from_bits(0x7FC0_1234);
        let result = number::f32(f32::from_bits(0x7FC0_1234), &[operand, 1.0]);

        assert_eq!(result.to_bits(), 0x7FC0_1234);
    }

    #[test]
    fn right_angles_are_exact() {
        assert_eq!(number::sin_cos(90.0), (1.0, 0.0));
        assert_eq!(number::sin_cos(180.0), (0.0, -1.0));
        assert_eq!(number::sin_cos(-90.0), (-1.0, 0.0));
        assert_eq!(number::sin_cos(360_000.0), (0.0, 1.0));
        assert!(number::sin_cos(90.0).1.is_sign_positive());
        assert_eq!(
            [90.0, 270.0, -90.0].map(number::tan),
            [f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY]
        );
        assert_eq!([0.0, 180.0, 45.0, 135.0].map(number::tan), [0.0, 0.0, 1.0, -1.0]);
    }

    #[test]
    fn other_angles_match_byond() {
        assert_eq!(number::sin_cos(89.999).1, 1.744_370_5e-5);
        assert_eq!(number::sin_cos(137.3).1, -0.734_914_66);
        assert_eq!(number::sin_cos(1e6).0, -0.984_807_7);
        assert_eq!(number::tan(60.0), 1.732_050_9);
    }

    #[test]
    fn finite_results_are_untouched() {
        assert_eq!(number::f32(3.0, &[1.0, 2.0]), 3.0);
        assert_eq!(number::f32(f32::INFINITY, &[f32::INFINITY, 1.0]), f32::INFINITY);
    }
}
