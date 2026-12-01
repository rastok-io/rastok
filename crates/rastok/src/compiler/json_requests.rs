//! JSON request constraints use resolved producer types, not the codec's
//! dynamic input pin. No source type is guessed from a runtime value.

use crate::datatype::{DataType, TemporalType};
use crate::diagnostics::{Bag, Diagnostic, Phase};
use crate::plan::{AttrSetting, ValidatedExecutionPlan};

pub(super) fn check_struct_tests(
    plan: &ValidatedExecutionPlan,
    hir: &super::hir::Hir,
    sources: &[&str],
    bag: &mut Bag,
) {
    use super::lexer::{Lexer, TokenKind};
    for (owner, port, target, span) in &hir.input_struct_tests {
        let producers = plan.edges().iter().filter(|e| {
            e.to.as_ref().is_some_and(|to| {
                &plan.nodes[to.node.index()].path == owner && to.port.name() == port
            })
        });
        let codec_output = plan
            .nodes
            .iter()
            .any(|n| &n.path == owner && crate::connector::stdlib::schemaless_json_output(n, port));
        let inputs = if codec_output {
            vec![format!("`{owner}.{port}`")]
        } else {
            let sources: Option<std::collections::BTreeSet<_>> = producers
                .map(|e| {
                    let node = &plan.nodes[e.from.node.index()];
                    let port = e.from.port.name();
                    crate::connector::stdlib::schemaless_json_output(node, port)
                        .then(|| format!("`{}.{port}`", node.path))
                })
                .collect();
            let Some(sources) = sources.filter(|s| !s.is_empty()) else {
                continue;
            };
            sources.into_iter().collect()
        };
        // Use the author's alias, not the first structurally identical type in the unit.
        let source = sources
            .get(span.source().index() as usize)
            .and_then(|s| s.get(span.range()))
            .unwrap_or("");
        let mut lexer = Lexer::new(span.source(), source);
        let mut scratch = Bag::default();
        let mut name = "struct";
        loop {
            let token = lexer.next(&mut scratch);
            if token.kind == TokenKind::Eof {
                break;
            }
            if token.text == "is" {
                let candidate = lexer.peek(&mut scratch).text;
                if hir
                    .named_schemas
                    .iter()
                    .any(|(n, s)| n == candidate && s.ty() == target)
                {
                    name = candidate;
                    break;
                }
            }
        }
        let owner = if owner.is_root() {
            "app".to_string()
        } else {
            owner.to_string()
        };
        let message = format!(
            "JSON objects from the codec reach `{owner}.{port}` as maps, not structs; use `as? {name}`"
        );
        bag.push(
            Diagnostic::new(super::check::E_EXPR, Phase::Check, message)
                .with_span(*span)
                .with_field("detail", format!("JSON source: {}", inputs.join(", "))),
        );
    }
}

pub(super) fn check(plan: &ValidatedExecutionPlan, bag: &mut Bag) {
    use crate::connector::stdlib::{
        HTTP_CLIENT_CONNECTOR_ID, HTTP_SERVER_CONNECTOR_ID, PROCESS_CONNECTOR_ID,
        WEBSOCKET_CLIENT_CONNECTOR_ID, WEBSOCKET_SERVER_CONNECTOR_ID,
    };

    // Composed edges preserve the actual producer through passive Graph
    // boundaries. Port inference has closed before this check runs.
    for edge in plan.edges() {
        let Some(target) = &edge.to else { continue };
        let node = &plan.nodes[target.node.index()];
        let Some(connector) = node.connector() else {
            continue;
        };
        if target.port.name() != "in"
            || !matches!(
                connector.contract.as_str(),
                HTTP_CLIENT_CONNECTOR_ID
                    | HTTP_SERVER_CONNECTOR_ID
                    | PROCESS_CONNECTOR_ID
                    | WEBSOCKET_CLIENT_CONNECTOR_ID
                    | WEBSOCKET_SERVER_CONNECTOR_ID
            )
            || !matches!(connector.attribute("codec"), Some(AttrSetting::Word(codec))
                if matches!(codec.as_str(), "json" | "jsonl" | "ndjson"))
        {
            continue;
        }
        let Some(source) = plan.resolved_ports().endpoint_type(&edge.from) else {
            continue;
        };
        let Some((path, ty)) = first_non_json_type(source, "") else {
            continue;
        };
        let hint = match ty {
            DataType::TaggedUnion(_) => {
                "a tagged union needs an explicit JSON discriminator projection"
            }
            DataType::Temporal(_) | DataType::Uuid => {
                "temporal and UUID values need an explicit conversion before JSON encoding"
            }
            DataType::Bytes(_) => "bytes need an explicit conversion before JSON encoding",
            DataType::Map(_) => "JSON objects require string keys",
            _ => continue,
        };
        let location = if path.is_empty() {
            "the payload".to_owned()
        } else {
            format!("field `{path}`")
        };
        let type_name = match ty {
            DataType::Map(_) => "map with non-string keys".to_owned(),
            DataType::Temporal(temporal) => match temporal {
                TemporalType::Date(_) => "date",
                TemporalType::Time(_) => "time",
                TemporalType::Timestamp { .. } => "timestamp",
                TemporalType::TimestampNtz(_) => "timestamp_ntz",
                TemporalType::Duration(_) => "duration",
                TemporalType::Interval(_) => "interval",
            }
            .to_owned(),
            _ => ty.to_string(),
        };
        let detail = format!(
            "`{}.{}` receives a value with no JSON form from `{}.{}`: {location} has type {type_name}; {hint}",
            node.path,
            target.port,
            plan.nodes[edge.from.node.index()].path,
            edge.from.port
        );
        bag.push(
            Diagnostic::new(super::check::E_TYPE_INVALID, Phase::Check, detail.clone())
                .with_field("detail", detail),
        );
    }
}

/// The writer emits finite floats, decimals, enum symbols and structural
/// unions. Its response-deserialization profile is narrower and cannot be
/// reused here. Variant leaves stay subject to the runtime encoder.
fn first_non_json_type<'a>(ty: &'a DataType, path: &str) -> Option<(String, &'a DataType)> {
    match ty {
        DataType::Bytes(_) | DataType::Temporal(_) | DataType::Uuid | DataType::TaggedUnion(_) => {
            Some((path.to_owned(), ty))
        }
        DataType::Map(map) if map.key() != &DataType::String => Some((path.to_owned(), ty)),
        DataType::Map(map) => first_non_json_type(map.value(), &format!("{path}[]")),
        DataType::Array(array) => first_non_json_type(array.element(), &format!("{path}[]")),
        DataType::Struct(structure) => structure.fields().iter().find_map(|field| {
            let field_path = if path.is_empty() {
                field.name().to_owned()
            } else {
                format!("{path}.{}", field.name())
            };
            first_non_json_type(field.ty(), &field_path)
        }),
        DataType::StructuralUnion(union) => union
            .branches()
            .iter()
            .find_map(|branch| first_non_json_type(branch, path)),
        DataType::Null
        | DataType::Bool
        | DataType::Integer(_)
        | DataType::Float(_)
        | DataType::Decimal(_)
        | DataType::Number
        | DataType::String
        | DataType::BoundedString(_)
        | DataType::Enum(_)
        | DataType::Variant => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datatype::{IntervalUnit, StructType, TypeField};

    #[test]
    fn intervals_refuse_as_fields_and_array_elements_without_source_syntax() {
        for unit in [
            IntervalUnit::YearMonth,
            IntervalUnit::DayTime,
            IntervalUnit::MonthDayNano,
            IntervalUnit::MonthDayMillisUnsigned,
        ] {
            let interval = DataType::Temporal(TemporalType::Interval(unit));
            for (field_type, path) in [
                (interval.clone(), "at"),
                (DataType::array(interval.clone()), "at[]"),
            ] {
                let record = DataType::Struct(
                    StructType::new(vec![TypeField::new("at", field_type)])
                        .expect("one field has a valid name"),
                );
                assert_eq!(
                    first_non_json_type(&record, ""),
                    Some((path.to_owned(), &interval)),
                    "{unit:?}",
                );
            }
        }
    }
}
