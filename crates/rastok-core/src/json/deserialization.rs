//! Converts parsed JSON values to the type declared by the codec schema.

use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec::Vec;

use crate::datatype::{ConformanceReason, ConformanceViolation, DataType, TemporalType, TimeZone};
use crate::value::{Value, ValueKind, ValuePathSegment};

/// Struct-member policy chosen by a validated codec, never by response contents.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DeserializationPolicy {
    /// Every declared member must be present, and no extra member is admitted.
    #[default]
    Strict,
    /// Omit extra struct members and normalize absent nullable members to null.
    /// Declared maps and variant subtrees retain their contents.
    Projected,
}

/// Whether the exact JSON deserialization profile defines this entire schema.
/// A declared UTC timestamp has one spelling; no convention is guessed.
#[must_use]
pub fn supports_type(ty: &DataType) -> bool {
    fn supported(ty: &DataType) -> bool {
        match ty {
            DataType::Null
            | DataType::Bool
            | DataType::Integer(_)
            | DataType::Decimal(_)
            | DataType::Number
            | DataType::Float(crate::datatype::FloatType::Binary64)
            | DataType::String
            | DataType::BoundedString(_)
            | DataType::Enum(_)
            | DataType::Temporal(TemporalType::Timestamp {
                zone: TimeZone::Utc,
                ..
            })
            | DataType::Variant => true,
            DataType::Struct(record) => record.fields().iter().all(|field| supported(field.ty())),
            DataType::Array(array) => supported(array.element()),
            DataType::Map(map) => map.key() == &DataType::String && supported(map.value()),
            DataType::StructuralUnion(union) => {
                union.branches().len() == 2
                    && union.branches().contains(&DataType::Null)
                    && union.branches().iter().all(supported)
            }
            DataType::Float(_)
            | DataType::Bytes(_)
            | DataType::Temporal(_)
            | DataType::Uuid
            | DataType::TaggedUnion(_) => false,
        }
    }
    // Bound recursion even when called on a manually assembled, unvalidated type.
    ty.check_bounds().is_ok() && supported(ty)
}

/// Deserializes an already parsed JSON value using one explicit codec schema.
/// Objects become canonical structs by member name; all declared fields,
/// including nullable ones, must be present. Decimals rescale exactly.
///
/// # Errors
/// A path-bearing conformance refusal whose Display omits payload values.
/// Unsupported schema encodings refuse rather than selecting a convention.
pub fn deserialize(ty: &DataType, value: Value) -> Result<Value, Box<ConformanceViolation>> {
    deserialize_with_policy(ty, value, DeserializationPolicy::Strict)
}

/// Deserializes parsed JSON under an explicit member policy. Both profiles produce
/// ordinary closed structs and reject incompatible present values.
///
/// # Errors
/// The same path-bearing, payload-free conformance refusals as [`deserialize`].
pub fn deserialize_with_policy(
    ty: &DataType,
    value: Value,
    profile: DeserializationPolicy,
) -> Result<Value, Box<ConformanceViolation>> {
    let refusal = |reason| {
        Box::new(ConformanceViolation {
            name: "data".to_string(),
            path: Vec::new(),
            expected: ty.clone(),
            found: ValueKind::of(&value),
            reason,
        })
    };
    if !supports_type(ty) {
        return Err(refusal(ConformanceReason::TypeMismatch));
    }
    if let Err(error) = value.check_consistency() {
        return Err(refusal(ConformanceReason::MalformedValue(error.defect)));
    }
    deserialize_at(ty, value, profile)
}

fn at(
    result: Result<Value, Box<ConformanceViolation>>,
    segment: ValuePathSegment,
) -> Result<Value, Box<ConformanceViolation>> {
    result.map_err(|mut error| {
        error.path.insert(0, segment);
        error
    })
}

fn deserialize_at(
    ty: &DataType,
    value: Value,
    profile: DeserializationPolicy,
) -> Result<Value, Box<ConformanceViolation>> {
    let found = ValueKind::of(&value);
    let refusal = |reason| {
        Box::new(ConformanceViolation {
            name: "data".to_string(),
            path: Vec::new(),
            expected: ty.clone(),
            found,
            reason,
        })
    };
    let value = match (ty, value) {
        (ty, value) if ty.is_numeric() => ty
            .read_materialized(value)
            .ok_or_else(|| refusal(ConformanceReason::TypeMismatch))?,
        (DataType::Struct(record), Value::Map(mut members)) => {
            let mut fields = Vec::with_capacity(record.fields().len());
            for field in record.fields() {
                let value = match members.remove(field.name()) {
                    Some(value) => value,
                    None if profile == DeserializationPolicy::Projected
                        && DataType::Null.is_assignable_to(field.ty()) =>
                    {
                        Value::Null
                    }
                    None => {
                        return Err(refusal(ConformanceReason::MissingField(
                            field.name().to_string(),
                        )));
                    }
                };
                let value = at(
                    deserialize_at(field.ty(), value, profile),
                    ValuePathSegment::Field(field.name().to_string()),
                )?;
                fields.push((field.name().to_string(), value));
            }
            if profile == DeserializationPolicy::Strict
                && let Some(name) = members.keys().next()
            {
                return Err(refusal(ConformanceReason::UnexpectedField(name.clone())));
            }
            Value::Struct(fields)
        }
        (DataType::Array(array), Value::Array(elements)) => {
            let values = elements
                .into_iter()
                .enumerate()
                .map(|(index, value)| {
                    at(
                        deserialize_at(array.element(), value, profile),
                        ValuePathSegment::Index(index),
                    )
                })
                .collect::<Result<_, _>>()?;
            Value::Array(values)
        }
        (DataType::Map(map), Value::Map(members)) => {
            let values = members
                .into_iter()
                .map(|(name, value)| {
                    at(
                        deserialize_at(map.value(), value, profile),
                        ValuePathSegment::MapValue(name.clone()),
                    )
                    .map(|value| (name, value))
                })
                .collect::<Result<_, _>>()?;
            Value::Map(values)
        }
        (DataType::StructuralUnion(union), value) => {
            // This profile admits only T | null, so selection is unique before
            // conversion; there is no first-success coercion between branches.
            let is_null = matches!(value, Value::Null);
            let (index, branch) = union
                .branches()
                .iter()
                .enumerate()
                .find(|(_, branch)| (**branch == DataType::Null) == is_null)
                .ok_or_else(|| refusal(ConformanceReason::TypeMismatch))?;
            let value = deserialize_at(branch, value, profile)?;
            Value::StructuralUnion {
                branch: u16::try_from(index)
                    .map_err(|_| refusal(ConformanceReason::TypeMismatch))?,
                value: Box::new(value),
            }
        }
        (DataType::Variant, value) => super::schemaless_field(value)
            .ok_or_else(|| refusal(ConformanceReason::TypeMismatch))?,
        (DataType::Enum(_), Value::String(symbol)) => Value::Enum(symbol),
        (
            DataType::Temporal(TemporalType::Timestamp {
                zone: TimeZone::Utc,
                ..
            }),
            Value::String(spelling),
        ) => Value::Timestamp(
            crate::time::Timestamp::parse_utc(&spelling)
                .ok_or_else(|| refusal(ConformanceReason::TypeMismatch))?,
        ),
        (_, value) => value,
    };
    match ty.check_value_type("data", &value) {
        Err(error) => Err(Box::new(error)),
        Ok(()) => Ok(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datatype::{DecimalType, EnumType, StructType, TypeField};
    use alloc::string::String;
    use alloc::vec;

    fn record(fields: Vec<(&str, DataType)>) -> DataType {
        DataType::Struct(
            StructType::new(
                fields
                    .into_iter()
                    .map(|(name, ty)| TypeField::new(name, ty))
                    .collect(),
            )
            .unwrap(),
        )
    }

    fn response() -> DataType {
        record(vec![
            ("usage", record(vec![("tokens", DataType::UINT)])),
            ("cost", DataType::Decimal(DecimalType::new(38, 18).unwrap())),
        ])
    }

    fn read(ty: &DataType, text: &str) -> Result<Value, Box<ConformanceViolation>> {
        let (value, consumed) = crate::json::parse_schema_value(text).unwrap();
        assert_eq!(consumed, text.len());
        deserialize(ty, value)
    }

    #[test]
    fn a_schema_keeps_exact_numeric_tokens_but_not_in_a_dynamic_subtree() {
        let ty = record(vec![
            ("exact", DataType::Decimal(DecimalType::new(25, 5).unwrap())),
            ("open", DataType::Variant),
        ]);
        let value = read(
            &ty,
            r#"{"exact":12345678901234567890.12345,"open":[{"fraction":19.99}]}"#,
        )
        .unwrap();
        let Value::Struct(fields) = value else {
            panic!("expected a record")
        };
        assert_eq!(
            fields[0].1,
            Value::Decimal {
                unscaled: 1234567890123456789012345,
                scale: 5
            }
        );
        let Value::Array(items) = &fields[1].1 else {
            panic!("expected an array")
        };
        let Value::Map(map) = &items[0] else {
            panic!("expected an object")
        };
        assert!(matches!(map["fraction"], Value::Double(n) if n == 19.99));
        assert!(read(&ty, r#"{"exact":7,"open":[12345678901234567890123]}"#).is_err());
        assert!(
            matches!(read(&DataType::DOUBLE, "19.99").unwrap(), Value::Double(n) if n == 19.99)
        );
    }

    #[test]
    fn materialized_numeric_fields_agree_with_strict_codec_conversion() {
        let ty = record(vec![
            ("ids", DataType::array(DataType::LONG)),
            (
                "amounts",
                DataType::string_map(
                    DataType::Decimal(DecimalType::new(10, 2).unwrap())
                        .optional()
                        .unwrap(),
                ),
            ),
        ]);
        for (body, accepted) in [
            (
                r#"{"ids":["9007199254740993",7],"amounts":{"one":"19.99","none":null}}"#,
                true,
            ),
            (r#"{"ids":[],"amounts":{}}"#, true),
            (r#"{"ids":["1.5"],"amounts":{}}"#, false),
            (r#"{"ids":[],"amounts":{"too_precise":"0.001"}}"#, false),
            (r#"{"ids":[],"wrong":{}}"#, false),
            (r#"{"ids":[],"amounts":{},"extra":0}"#, false),
        ] {
            let value = crate::json::parse_value(body).unwrap().0;
            let cast = ty.read_materialized(value);
            assert_eq!(cast.is_some(), accepted, "{body}");
            assert_eq!(cast, read(&ty, body).ok(), "{body}");
        }
    }

    #[test]
    fn only_declared_decimal_long_and_ulong_read_numeric_strings() {
        use crate::datatype::{DecimalType, numeric};
        for (ty, spelling, expected) in [
            (
                DataType::Number,
                "19.990",
                numeric::exact_text("19.990").unwrap(),
            ),
            (
                DataType::Decimal(DecimalType::new(10, 2).unwrap()),
                "19.99",
                Value::Decimal {
                    unscaled: 1999,
                    scale: 2,
                },
            ),
            (
                DataType::LONG,
                "9007199254740993",
                Value::Int(9_007_199_254_740_993),
            ),
            (
                DataType::ULONG,
                "18446744073709551615",
                Value::Uint(u64::MAX),
            ),
        ] {
            assert_eq!(
                deserialize(&ty, Value::String(spelling.into())).unwrap(),
                expected
            );
            for bad in ["abc", "+7", "01", " 7", "7.", "7e"] {
                assert!(
                    deserialize(&ty, Value::String(bad.into())).is_err(),
                    "{ty:?} {bad}"
                );
            }
        }
        assert!(read(&DataType::INT, r#""7""#).is_err());
        assert!(read(&DataType::ULONG, r#""-1""#).is_err());
        assert!(read(&DataType::LONG, r#""1.5""#).is_err());
        assert!(read(&DataType::LONG, r#""9223372036854775808""#).is_err());
        assert!(matches!(
            read(&DataType::Variant, r#""7""#).unwrap(),
            Value::String(_)
        ));
        assert_eq!(
            super::super::write_value(&read(&DataType::LONG, r#""9007199254740993""#).unwrap())
                .unwrap(),
            "9007199254740993"
        );
    }

    #[test]
    fn a_declared_utc_timestamp_converts_only_a_valid_utc_string() {
        let ty = record(vec![("due", DataType::TIMESTAMP)]);
        let value = read(&ty, r#"{"due":"1969-12-31T23:59:59.75Z"}"#).unwrap();
        assert_eq!(
            value,
            Value::Struct(vec![(
                "due".into(),
                Value::Timestamp(crate::time::Timestamp::try_new(-1, 750_000_000).unwrap())
            )])
        );
        for body in [
            r#"{"due":"not a date"}"#,
            r#"{"due":"2026-02-30T00:00:00Z"}"#,
            r#"{"due":"2026-01-01T01:00:00+01:00"}"#,
            r#"{"due":null}"#,
        ] {
            assert!(read(&ty, body).is_err(), "{body}");
        }
        let optional = DataType::TIMESTAMP.optional().unwrap();
        assert!(
            matches!(read(&optional, "null").unwrap(), Value::StructuralUnion { value, .. } if *value == Value::Null)
        );
        assert_eq!(
            read(&DataType::Variant, r#""1970-01-01T00:00:00Z""#).unwrap(),
            Value::String("1970-01-01T00:00:00Z".into())
        );
        assert!(!supports_type(&DataType::DURATION));
    }

    #[test]
    fn object_members_deserialize_by_name_with_exact_decimal_and_integer_values() {
        let a = read(&response(), r#"{"usage":{"tokens":120},"cost":0.0042}"#).unwrap();
        let b = read(&response(), r#"{"cost":42e-4,"usage":{"tokens":120}}"#).unwrap();
        assert_eq!(a, b);
        assert_eq!(
            a,
            Value::Struct(vec![
                (
                    String::from("cost"),
                    Value::Decimal {
                        unscaled: 4_200_000_000_000_000,
                        scale: 18
                    }
                ),
                (
                    String::from("usage"),
                    Value::Struct(vec![(String::from("tokens"), Value::Uint(120))])
                ),
            ])
        );
        assert!(response().accepts(&a));
    }

    #[test]
    fn arrays_maps_enums_and_explicit_null_use_the_same_recursive_rule() {
        let choice = DataType::Enum(EnumType::new(vec![String::from("ok")]).unwrap());
        let ty = record(vec![(
            "rows",
            DataType::array(DataType::string_map(choice.optional().unwrap())),
        )]);
        let value = read(&ty, r#"{"rows":[{"one":"ok","two":null}]}"#).unwrap();
        assert!(ty.accepts(&value));
        assert!(matches!(
            read(&ty, r#"{}"#).unwrap_err().reason,
            ConformanceReason::MissingField(_)
        ));
    }

    #[test]
    fn wrong_missing_and_extra_members_never_become_zero_or_partial_records() {
        for json in [
            r#"{"usage":{"tokens":-1},"cost":0}"#,
            r#"{"usage":{"tokens":1.5},"cost":0}"#,
            r#"{"usage":{},"cost":0}"#,
            r#"{"usage":{"tokens":1,"extra":2},"cost":0}"#,
        ] {
            let error = read(&response(), json).unwrap_err();
            assert_eq!(
                error.path.first(),
                Some(&ValuePathSegment::Field(String::from("usage")))
            );
        }
        let error = read(
            &response(),
            r#"{"usage":{"tokens":"PRIVATE-CONTENT"},"cost":0}"#,
        )
        .unwrap_err();
        assert_eq!(error.path.len(), 2);
        assert!(!error.to_string().contains("PRIVATE-CONTENT"));
    }

    #[test]
    fn projected_members_normalize_without_weakening_ordinary_structs() {
        let ty = record(vec![
            ("count", DataType::UINT.optional().unwrap()),
            ("required", DataType::String),
        ]);
        let project = |json| {
            let (value, _) = crate::json::parse_value(json).unwrap();
            deserialize_with_policy(&ty, value, DeserializationPolicy::Projected)
        };
        let absent = project(r#"{"required":"ok","extra":"NOT-RETAINED"}"#).unwrap();
        assert_eq!(
            absent,
            project(r#"{"required":"ok","count":null}"#).unwrap()
        );
        assert!(ty.accepts(&absent));
        assert!(!alloc::format!("{absent:?}").contains("NOT-RETAINED"));
        assert_ne!(absent, project(r#"{"required":"ok","count":0}"#).unwrap());
        for json in [
            r#"{"count":1}"#,
            r#"{"required":null}"#,
            r#"{"required":"ok","count":"PRIVATE-CONTENT"}"#,
            r#"{"required":"ok","count":-1}"#,
            r#"{"required":"ok","count":1.5}"#,
        ] {
            let error = project(json).unwrap_err();
            assert!(!error.to_string().contains("PRIVATE-CONTENT"));
        }
        assert!(read(&ty, r#"{"required":"ok"}"#).is_err());
        assert!(read(&ty, r#"{"required":"ok","count":null,"extra":0}"#).is_err());
        assert!(
            ty.check_value_type(
                "data",
                &Value::Struct(vec![("required".into(), Value::String("ok".into()))])
            )
            .is_err()
        );
    }

    #[test]
    fn projection_recurses_into_structs_but_retains_map_keys_and_variant_subtrees() {
        let row = record(vec![("value", DataType::UINT.optional().unwrap())]);
        let ty = record(vec![
            ("rows", DataType::array(row.clone())),
            ("map", DataType::string_map(row)),
            ("raw", DataType::Variant),
        ]);
        let (value, _) = crate::json::parse_value(
            r#"{
          "rows":[{"extra":true}],"map":{"one":{},"two":{"value":5}},
          "raw":{"preserved":[1,null,{"more":true}]},"extra":0
        }"#,
        )
        .unwrap();
        let deserialized =
            deserialize_with_policy(&ty, value, DeserializationPolicy::Projected).unwrap();
        assert!(ty.accepts(&deserialized));
        let Value::Struct(fields) = deserialized else {
            panic!("struct")
        };
        let Value::Map(map) = &fields[0].1 else {
            panic!("map")
        };
        assert_eq!(map.len(), 2);
        assert!(map.contains_key("one") && map.contains_key("two"));
        assert!(alloc::format!("{:?}", fields[1].1).contains("preserved"));
        assert!(alloc::format!("{:?}", fields[1].1).contains("more"));
        assert!(!alloc::format!("{:?}", fields[2].1).contains("extra"));
    }

    #[test]
    fn decimals_never_round_and_unsigned_widths_remain_checked() {
        let cents = DataType::Decimal(DecimalType::new(4, 2).unwrap());
        assert!(read(&cents, "0.001").is_err());
        assert!(read(&cents, "100").is_err());
        assert_eq!(
            read(&cents, "12.30").unwrap(),
            Value::Decimal {
                unscaled: 1230,
                scale: 2
            }
        );
        assert_eq!(
            read(&DataType::ULONG, "18446744073709551615").unwrap(),
            Value::Uint(u64::MAX)
        );
        assert!(read(&DataType::INT, "18446744073709551615").is_err());
    }

    #[test]
    fn unsupported_encodings_are_not_inferred_from_strings_or_numbers() {
        for ty in [DataType::BYTES, DataType::Uuid, DataType::FLOAT] {
            assert!(!supports_type(&record(vec![("x", ty.clone())])));
            assert!(deserialize(&ty, Value::String(String::from("guess"))).is_err());
        }
    }
}
