//! Representation changes for checked numeric conversions. Boundary conformance
//! still checks the actual carrier; it never calls this operation.

use super::{DataType, FloatType, IntegerType, narrow_decimal, rescale_decimal};
use crate::json::{DeclaredNumber, parse_declared_number};
use crate::value::Value;
use alloc::{format, string::String};

pub(crate) fn exact_text(text: &str) -> Option<Value> {
    match parse_declared_number(text).ok()? {
        DeclaredNumber::Int(n) => Some(Value::Int(n)),
        DeclaredNumber::Decimal { unscaled, scale } => Some(Value::Decimal { unscaled, scale }),
    }
}

fn parts(value: &Value) -> Option<(i128, i32)> {
    match value {
        Value::Int(n) => Some((i128::from(*n), 0)),
        Value::Uint(n) => Some((i128::from(*n), 0)),
        Value::Decimal { unscaled, scale } => Some((*unscaled, *scale)),
        _ => None,
    }
}

pub(crate) fn normalized(mut coefficient: i128, mut scale: i64) -> (i128, i64) {
    if coefficient == 0 {
        return (0, 0);
    }
    while coefficient % 10 == 0 {
        coefficient /= 10;
        scale -= 1;
    }
    (coefficient, scale)
}

// Round a binary64 carrier directly to the binary16 grid, including
// subnormals, ties to even, signed zero and overflow. Going through f32
// instead would introduce a second rounding near a midpoint.
pub(crate) fn half(x: f64) -> f64 {
    let a = x.abs();
    if !x.is_finite() || a == 0.0 {
        return x;
    }
    if a >= 65520.0 {
        return f64::INFINITY.copysign(x);
    }
    // Half of the least positive subnormal is 2^-25.
    if a <= f64::from_bits((1023 - 25) << 52) {
        return 0.0_f64.copysign(x);
    }
    let exponent = ((a.to_bits() >> 52) as i32 - 1023).max(-14);
    let step = f64::from_bits(((exponent - 10 + 1023) as u64) << 52);
    let scaled = a / step;
    let floor = scaled as u16;
    let fraction = scaled - f64::from(floor);
    let up = fraction > 0.5 || (fraction == 0.5 && floor % 2 == 1);
    (f64::from(floor + u16::from(up)) * step).copysign(x)
}

pub(crate) fn float_spelling(x: f64, width: FloatType) -> String {
    match width {
        FloatType::Binary64 => format!("{x:e}"),
        FloatType::Binary32 => format!("{:e}", x as f32),
        FloatType::Binary16 => {
            // Five significant digits suffice to round-trip every binary16.
            // At powers of two the two rounding intervals have unequal widths;
            // either neighbor of the nearest decimal can be the shorter one.
            for precision in 0..5 {
                let text = format!("{x:.precision$e}");
                if text.parse::<f64>().is_ok_and(|n| half(n) == x) {
                    return text;
                }
                if let Some((mantissa, exp)) = text.split_once('e')
                    && let (Ok(c), Ok(exp)) =
                        (mantissa.replace('.', "").parse::<i32>(), exp.parse::<i32>())
                {
                    for candidate in [c - 1, c + 1] {
                        let next = format!("{candidate}e{}", exp - precision as i32);
                        if next.parse::<f64>().is_ok_and(|n| half(n) == x) {
                            return next;
                        }
                    }
                }
            }
            format!("{x:e}")
        }
    }
}

pub(crate) fn rendered_exact(x: f64, width: FloatType) -> Option<Value> {
    x.is_finite()
        .then(|| float_spelling(x, width))
        .and_then(|s| exact_text(&s))
}

// Display and conversion use the same shortest digits. Only placement of
// the point differs: scalar display is plain, while conversion uses an exponent.
pub(crate) fn display_float(x: f64, width: FloatType) -> String {
    if !x.is_finite() {
        return float_spelling(x, width);
    }
    if x == 0.0 {
        return String::from(if x.is_sign_negative() { "-0" } else { "0" });
    }
    match rendered_exact(x, width) {
        Some(Value::Int(i)) => alloc::string::ToString::to_string(&i),
        Some(Value::Decimal { unscaled, scale }) => {
            let mut text = String::new();
            if crate::json::write_decimal(unscaled, scale, &mut text).is_ok() {
                return text;
            }
            float_spelling(x, width)
        }
        _ => float_spelling(x, width),
    }
}

pub(crate) fn float_candidate(text: &str, width: FloatType) -> Option<f64> {
    match width {
        FloatType::Binary32 => text.parse::<f32>().ok().map(f64::from),
        FloatType::Binary64 => text.parse().ok(),
        FloatType::Binary16 => text.parse::<f64>().ok().map(half),
    }
}

// Compare c × 10^(-s) to the IEEE significand × 2^e without rounding c
// to f64. In particular, two adjacent integers above 2^53 must not alias.
fn binary_exact(c: i128, s: i32, x: f64) -> bool {
    if !x.is_finite() || c == 0 || x == 0.0 {
        return c == 0 && x == 0.0;
    }
    if c.is_negative() != x.is_sign_negative() {
        return false;
    }
    let bits = x.abs().to_bits();
    let exponent = (bits >> 52) as i32;
    let mantissa = (bits & ((1 << 52) - 1)) | (u64::from(exponent != 0) << 52);
    let power = exponent.max(1) - 1023 - 52;
    let mag = c.unsigned_abs();
    if mag.trailing_zeros() as i64 - i64::from(s)
        != i64::from(power) + i64::from(mantissa.trailing_zeros())
    {
        return false;
    }
    let mut decimal = mag >> mag.trailing_zeros();
    let mut binary = u128::from(mantissa >> mantissa.trailing_zeros());
    let scaled = if s >= 0 { &mut decimal } else { &mut binary };
    for _ in 0..s.unsigned_abs() {
        if !scaled.is_multiple_of(5) {
            return false;
        }
        *scaled /= 5;
    }
    decimal == binary
}

/// Runtime conversions accept only an exact value or the destination's own
/// shortest decimal. Unlike a compiler diagnostic they never need to report
/// the nearest *rejected* float. A binary64 parse locates the candidate; if
/// rounding twice crossed a binary32 midpoint, only its neighbor towards
/// the wide value can be the answer. Both undergo the same lossless test.
fn fitting_float(
    text: &str,
    target: FloatType,
    mut fits: impl FnMut(f64) -> bool,
) -> Option<Value> {
    let wide: f64 = text.parse().ok()?;
    let candidate = match target {
        FloatType::Binary64 => wide,
        FloatType::Binary32 => f64::from(wide as f32),
        FloatType::Binary16 => half(wide),
    };
    if fits(candidate) {
        return Some(Value::Double(candidate));
    }
    if target == FloatType::Binary32 && candidate != wide {
        let narrow = candidate as f32;
        let next = f64::from(if wide < candidate {
            narrow.next_down()
        } else {
            narrow.next_up()
        });
        if fits(next) {
            return Some(Value::Double(next));
        }
    }
    None
}

pub(crate) fn convert(value: Value, source: &DataType, target: &DataType) -> Option<Value> {
    if let (Value::Double(n), DataType::Float(from)) = (&value, source) {
        if let DataType::Float(to) = target {
            if from == to
                || !n.is_finite()
                || *n == 0.0
                || (from.bits() > to.bits() && super::float_accepts(*to, *n))
            {
                return Some(value);
            }
            let text = float_spelling(*n, *from);
            let start = exact_text(&text)?;
            return fitting_float(&text, *to, |out| {
                rendered_exact(out, *to).is_some_and(|v| equivalent(&start, &v))
            });
        }
        if target == &DataType::Variant {
            return convert(value, source, &DataType::DOUBLE);
        }
        return convert(rendered_exact(*n, *from)?, &DataType::Number, target);
    }
    let (c, s) = parts(&value)?;
    match target {
        DataType::Number | DataType::Variant => Some(value),
        DataType::Integer(kind) => {
            let n = rescale_decimal(c, s, 0)?;
            match kind {
                IntegerType::Signed(w) => i64::try_from(n)
                    .ok()
                    .filter(|n| w.signed_accepts(*n))
                    .map(Value::Int),
                IntegerType::Unsigned(w) => u64::try_from(n)
                    .ok()
                    .filter(|n| w.unsigned_accepts(*n))
                    .map(Value::Uint),
            }
        }
        DataType::Decimal(ty) => narrow_decimal(*ty, value),
        DataType::Float(width) => fitting_float(&format!("{c}e{}", -s), *width, |out| {
            binary_exact(c, s, out)
                || rendered_exact(out, *width).is_some_and(|other| equivalent(&value, &other))
        }),
        _ => None,
    }
}

/// Exact numeric equality without materializing a common fixed precision.
pub(crate) fn equivalent(a: &Value, b: &Value) -> bool {
    parts(a)
        .zip(parts(b))
        .is_some_and(|((a, s), (b, t))| normalized(a, i64::from(s)) == normalized(b, i64::from(t)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datatype::DecimalType;

    #[test]
    fn runtime_binary32_conversions_agree_with_direct_decimal_rounding() {
        let oracle = |text: &str| {
            let source = exact_text(text).unwrap();
            let (c, s) = parts(&source).unwrap();
            let direct = f64::from(text.parse::<f32>().unwrap());
            let fits = binary_exact(c, s, direct)
                || rendered_exact(direct, FloatType::Binary32)
                    .is_some_and(|shown| equivalent(&source, &shown));
            assert_eq!(
                convert(source, &DataType::Number, &DataType::FLOAT),
                fits.then_some(Value::Double(direct)),
                "{text}"
            );
        };
        for s in [
            "1.00000005960464477539062499",
            "1.00000005960464477539062501",
            "-1.00000005960464477539062501",
            "16777216",
            "16777217",
            "0.1",
            "4.099999904632568359375",
            "1e-45",
            "3.4028235e38",
            "1e39",
        ] {
            oracle(s);
        }
        let mut bits = 0x37acf21du32;
        for _ in 0..4096 {
            bits ^= bits << 13;
            bits ^= bits >> 17;
            bits ^= bits << 5;
            let n = f32::from_bits(bits);
            if n.is_finite() {
                oracle(&format!("{n:e}"));
            }
        }
    }

    #[test]
    fn shared_float_digits_preserve_display() {
        use alloc::string::ToString;
        let mut sample = 0x1234_5678_9abc_def0u64;
        for _ in 0..32_768 {
            sample ^= sample << 13;
            sample ^= sample >> 7;
            sample ^= sample << 17;
            let n = f64::from_bits(sample);
            assert_eq!(display_float(n, FloatType::Binary64), n.to_string());
            let n = f32::from_bits(sample as u32);
            assert_eq!(
                display_float(f64::from(n), FloatType::Binary32),
                n.to_string()
            );
        }
        for n in [
            0.0,
            -0.0,
            0.1,
            f64::from_bits(1),
            f64::MIN_POSITIVE,
            f64::MAX,
            f64::MIN,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ] {
            assert_eq!(display_float(n, FloatType::Binary64), n.to_string());
        }
    }

    #[test]
    fn every_numeric_pair_preserves_seven_without_retyping_the_boundary() {
        let types = [
            DataType::INT,
            DataType::LONG,
            DataType::UINT,
            DataType::Number,
            DataType::Decimal(DecimalType::new(5, 2).unwrap()),
            DataType::Float(FloatType::Binary16),
            DataType::FLOAT,
            DataType::DOUBLE,
        ];
        for from in &types {
            let seven = convert(Value::Int(7), &DataType::INT, from).unwrap();
            for to in &types {
                let out = convert(seven.clone(), from, to).unwrap();
                assert!(to.accepts(&out), "{from} -> {to}: {out:?}");
                assert_eq!(convert(out, to, &DataType::INT), Some(Value::Int(7)));
            }
        }
        assert!(!DataType::FLOAT.accepts(&Value::Double(0.1)));
        assert!(!DataType::DOUBLE.accepts(&Value::Int(7)));
    }

    #[test]
    fn a_float_admits_the_exact_binary_value_even_when_it_displays_less_precision() {
        let spelling = "4.099999904632568359375";
        let out = Some(Value::Double(f64::from(4.1_f32)));
        assert_eq!(
            convert(
                exact_text(spelling).unwrap(),
                &DataType::Number,
                &DataType::FLOAT
            ),
            out
        );
        assert_eq!(
            convert(
                Value::Double(spelling.parse().unwrap()),
                &DataType::DOUBLE,
                &DataType::FLOAT
            ),
            out
        );
        assert_eq!(
            convert(
                exact_text("4.099999904632568359376").unwrap(),
                &DataType::Number,
                &DataType::FLOAT
            ),
            None
        );
    }

    #[test]
    fn the_shortest_rendering_decides_a_float_conversion_even_at_the_limits() {
        let f32 = |n: Value| convert(n, &DataType::Number, &DataType::FLOAT);
        assert_eq!(
            f32(Value::Int(16_777_216)),
            Some(Value::Double(16_777_216.0))
        );
        assert_eq!(f32(Value::Int(16_777_217)), None);
        assert_eq!(f32(exact_text("0.123456789").unwrap()), None);
        let tenth = f32(exact_text("0.1").unwrap()).unwrap();
        for to in [DataType::DOUBLE, DataType::Variant] {
            assert_eq!(
                convert(tenth.clone(), &DataType::FLOAT, &to),
                Some(Value::Double(0.1))
            );
        }
        for n in [f64::NEG_INFINITY, f64::INFINITY, f64::NAN, -0.0] {
            let Some(Value::Double(value)) =
                convert(Value::Double(n), &DataType::DOUBLE, &DataType::FLOAT)
            else {
                panic!("float special")
            };
            assert_eq!(n.to_bits(), value.to_bits());
            if !n.is_finite() {
                assert_eq!(
                    convert(Value::Double(n), &DataType::DOUBLE, &DataType::Number),
                    None
                );
            }
        }
    }
}
