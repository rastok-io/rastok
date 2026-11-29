//! Language equality needs the declared number leaves, not new payload tags.

use super::{EvalValue, keyed_map_eq_by, struct_fields_eq, values_equal, without_optional_null};
use crate::datatype::{DataType, IntegerType, StructType};
use crate::value::Value;

fn contains_number(ty: &DataType) -> bool {
    match ty {
        DataType::Number | DataType::Variant => true,
        DataType::Array(a) => contains_number(a.element()),
        DataType::Map(m) => contains_number(m.value()),
        DataType::Struct(s) => s.fields().iter().any(|f| contains_number(f.ty())),
        DataType::StructuralUnion(u) => u.branches().iter().any(contains_number),
        DataType::TaggedUnion(u) => u
            .cases()
            .iter()
            .any(|c| c.payload().fields().iter().any(|f| contains_number(f.ty()))),
        _ => false,
    }
}

pub(super) fn number_pair(a: &DataType, b: &DataType) -> bool {
    use DataType::{Decimal, Integer, Number};
    use IntegerType::Signed;
    matches!(
        (a, b),
        (Number, Number | Integer(Signed(_)) | Decimal(_))
            | (Integer(Signed(_)) | Decimal(_), Number)
    )
}

pub(super) fn needs_types(a: &DataType, b: &DataType) -> bool {
    let (a, b) = (without_optional_null(a), without_optional_null(b));
    if number_pair(a, b)
        || matches!((a, b), (DataType::Decimal(x), DataType::Decimal(y)) if x.scale() != y.scale())
    {
        return true;
    }
    use DataType::{Array, Map, Struct, StructuralUnion, TaggedUnion};
    matches!(
        (a, b),
        (Array(_), Array(_))
            | (Map(_), Map(_))
            | (Struct(_), Struct(_))
            | (TaggedUnion(_), TaggedUnion(_))
            | (StructuralUnion(_), _)
            | (_, StructuralUnion(_))
    ) && (contains_number(a) || contains_number(b))
}

// Strip zeros rather than scaling up. This never multiplies, rounds or
// allocates, even at opposite ends of the decimal128 exponent range.
fn exact(value: &EvalValue) -> Option<(i128, i64)> {
    let (coefficient, scale) = match value {
        EvalValue::Int(i) => (i128::from(*i), 0),
        EvalValue::Uint(u) => (i128::from(*u), 0),
        EvalValue::Decimal { unscaled, scale } => (*unscaled, i64::from(*scale)),
        _ => return None,
    };
    Some(normalized(coefficient, scale))
}

fn normalized(mut coefficient: i128, mut scale: i64) -> (i128, i64) {
    if coefficient == 0 {
        return (0, 0);
    }
    while coefficient % 10 == 0 {
        coefficient /= 10;
        scale -= 1;
    }
    (coefficient, scale)
}

fn rendered_double(value: f64) -> Option<(i128, i64)> {
    use crate::json::{DeclaredNumber, parse_declared_number};
    if !value.is_finite() {
        return None;
    }
    // The same shortest significand as Display, without hundreds of padding
    // zeros for very large values. The decimal reader keeps its normal budget.
    match parse_declared_number(&alloc::format!("{value:e}")).ok()? {
        DeclaredNumber::Int(n) => Some(normalized(i128::from(n), 0)),
        DeclaredNumber::Decimal { unscaled, scale } => Some(normalized(unscaled, i64::from(scale))),
    }
}

pub(super) fn numeric_values_equal(a: &EvalValue, b: &EvalValue) -> bool {
    match (a, b) {
        (EvalValue::Double(x), EvalValue::Double(y)) => x == y,
        (EvalValue::Double(x), y) | (y, EvalValue::Double(x)) => {
            exact(y).is_some_and(|n| rendered_double(*x) == Some(n))
        }
        _ => exact(a).zip(exact(b)).is_some_and(|(x, y)| x == y),
    }
}

pub(super) fn expression_equal(a: &EvalValue, at: &DataType, b: &EvalValue, bt: &DataType) -> bool {
    Context::Expression.equal(a, at, b, bt)
}

/// Compares an observed value with a constructed Lab expectation. The port
/// schema identifies number leaves; all other leaves keep their ordinary
/// materialized equality, including floating-point bits and union tags.
#[must_use]
pub fn assertion_values_equal(a: &Value, b: &Value, ty: &DataType) -> bool {
    if !contains_number(ty) {
        return a == b;
    }
    Context::Assertion.equal(&a.clone().into(), ty, &b.clone().into(), ty)
}

#[derive(Clone, Copy)]
enum Context {
    Expression,
    Assertion,
}

impl Context {
    fn equal(self, a: &EvalValue, at: &DataType, b: &EvalValue, bt: &DataType) -> bool {
        fn branch_type(ty: &DataType, branch: u16) -> Option<&DataType> {
            match ty {
                DataType::StructuralUnion(u) => u.branches().get(usize::from(branch)),
                _ => None,
            }
        }
        if let EvalValue::StructuralUnion { branch, value } = a {
            let at = branch_type(at, *branch).unwrap_or(&DataType::Variant);
            if let EvalValue::StructuralUnion {
                branch: other,
                value: rhs,
            } = b
            {
                return (!matches!(self, Self::Assertion) || branch == other)
                    && self.equal(
                        value,
                        at,
                        rhs,
                        branch_type(bt, *other).unwrap_or(&DataType::Variant),
                    );
            }
            return matches!(self, Self::Expression) && self.equal(value, at, b, bt);
        }
        if let EvalValue::StructuralUnion { branch, value } = b {
            return matches!(self, Self::Expression)
                && self.equal(
                    a,
                    at,
                    value,
                    branch_type(bt, *branch).unwrap_or(&DataType::Variant),
                );
        }
        let (at, bt) = (without_optional_null(at), without_optional_null(bt));
        if at == &DataType::Variant || bt == &DataType::Variant {
            return super::structural_values_equal(a, b, true);
        }
        if number_pair(at, bt)
            && let (Some(x), Some(y)) = (exact(a), exact(b))
        {
            return x == y;
        }
        match (a, at, b, bt) {
            (EvalValue::List(x), DataType::Array(xt), EvalValue::List(y), DataType::Array(yt)) => {
                x.len() == y.len()
                    && x.iter()
                        .zip(y)
                        .all(|(l, r)| self.equal(l, xt.element(), r, yt.element()))
            }
            (EvalValue::Map(x), DataType::Map(xt), EvalValue::Map(y), DataType::Map(yt)) => {
                x.len() == y.len()
                    && x.iter()
                        .zip(y)
                        .all(|((k, l), (j, r))| k == j && self.equal(l, xt.value(), r, yt.value()))
            }
            (
                EvalValue::KeyedMap(x),
                DataType::Map(xt),
                EvalValue::KeyedMap(y),
                DataType::Map(yt),
            ) => keyed_map_eq_by(x, y, |l, r| self.equal(l, xt.value(), r, yt.value())),
            (
                EvalValue::Struct(x),
                DataType::Struct(xt),
                EvalValue::Struct(y),
                DataType::Struct(yt),
            ) => self.fields(x, xt, y, yt),
            (
                EvalValue::TaggedUnion { case, payload: x },
                DataType::TaggedUnion(xt),
                EvalValue::TaggedUnion {
                    case: other,
                    payload: y,
                },
                DataType::TaggedUnion(yt),
            ) => {
                case == other
                    && xt
                        .cases()
                        .iter()
                        .find(|c| c.name() == case)
                        .zip(yt.cases().iter().find(|c| c.name() == other))
                        .is_some_and(|(l, r)| self.fields(x, l.payload(), y, r.payload()))
            }
            _ => match self {
                Self::Expression => values_equal(a, b),
                Self::Assertion => a == b,
            },
        }
    }

    fn fields(
        self,
        a: &[(alloc::string::String, EvalValue)],
        at: &StructType,
        b: &[(alloc::string::String, EvalValue)],
        bt: &StructType,
    ) -> bool {
        fn field<'a>(ty: &'a StructType, name: &str) -> &'a DataType {
            let fields = ty.fields();
            fields
                .binary_search_by(|f| f.name().cmp(name))
                .map_or(&DataType::Variant, |i| fields[i].ty())
        }
        struct_fields_eq(a, b, |name, l, r| {
            self.equal(l, field(at, name), r, field(bt, name))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datatype::MapType;

    #[test]
    fn variant_numbers_compare_by_value_not_storage_or_an_epsilon() {
        use crate::expr::{Signature, compile, eval};
        use alloc::collections::BTreeMap;
        let sig = Signature::new()
            .with("a", DataType::Variant)
            .with("b", DataType::Variant);
        let eq = compile("a == b", &sig).unwrap();
        let ne = compile("a != b", &sig).unwrap();
        let decimal = |unscaled, scale| EvalValue::Decimal { unscaled, scale };
        for (a, b, same) in [
            (EvalValue::Int(7), EvalValue::Uint(7), true),
            (EvalValue::Uint(7), decimal(700, 2), true),
            (decimal(70, 1), decimal(700, 2), true),
            (EvalValue::Double(0.1), decimal(1, 1), true),
            (EvalValue::Double(0.1 + 0.2), decimal(3, 1), false),
            (
                EvalValue::Double(9007199254740992.0),
                EvalValue::Uint(9007199254740993),
                false,
            ),
            (EvalValue::Double(-0.0), EvalValue::Uint(0), true),
            (EvalValue::Double(f64::INFINITY), EvalValue::Int(7), false),
            (
                EvalValue::Double(f64::NAN),
                EvalValue::Double(f64::NAN),
                false,
            ),
        ] {
            for (a, b) in [(&a, &b), (&b, &a)] {
                let bindings = BTreeMap::from([("a".into(), a.clone()), ("b".into(), b.clone())]);
                assert_eq!(
                    eval(&eq, &bindings).unwrap(),
                    EvalValue::Bool(same),
                    "{a:?}, {b:?}"
                );
                assert_eq!(eval(&ne, &bindings).unwrap(), EvalValue::Bool(!same));
            }
        }
    }

    #[test]
    fn a_keyed_map_compares_its_numbers_but_not_its_keys_by_value() {
        let ty = DataType::Map(MapType::new(DataType::INT, DataType::Number).unwrap());
        let map = |k, v| Value::KeyedMap(alloc::vec![(Value::Int(k), v)]);
        let a = map(1, Value::Uint(7));
        let b = map(
            1,
            Value::Decimal {
                unscaled: 700,
                scale: 2,
            },
        );
        let c = map(2, Value::Int(7));
        assert_ne!(a, b, "canonical values retain their representations");
        assert!(assertion_values_equal(&a, &b, &ty));
        assert!(!assertion_values_equal(&a, &c, &ty));
        assert!(expression_equal(&a.clone().into(), &ty, &b.into(), &ty));
        assert!(!expression_equal(&a.into(), &ty, &c.into(), &ty));
    }

    #[test]
    fn exact_comparison_never_expands_an_exponent_or_uses_a_float() {
        let d = |unscaled, scale| Value::Decimal { unscaled, scale };
        for (lhs, rhs, equal) in [
            (Value::Uint(u64::MAX), d(i128::from(u64::MAX) * 10, 1), true),
            (Value::Int(i64::MIN), d(i128::from(i64::MIN) * 10, 1), true),
            (d(0, -6143), d(0, 6144), true),
            (d(-10, 6144), d(-1, 6143), true),
            (d(10, -6142), d(1, -6143), true),
            (d(1, 6144), d(1, -6143), false),
            (d(10_i128.pow(37), 1), d(10_i128.pow(37) + 1, 1), false),
            (Value::Int(-1), Value::Uint(u64::MAX), false),
        ] {
            for (a, b) in [(&lhs, &rhs), (&rhs, &lhs)] {
                assert_eq!(assertion_values_equal(a, b, &DataType::Number), equal);
            }
        }
    }
}
