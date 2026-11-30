//! Expression reads have the same contract in source and a decoded package.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use rastok::compiler::compile;
use rastok::connector::contract::ContractCatalog;

fn assert_roundtrip_scenarios(source: &str, count: usize) {
    let compilation = compile(&[source], &ContractCatalog::try_m0().unwrap()).unwrap();
    let package = rastok::plan::encode(&compilation.plan, &compilation.hash);
    let (decoded, hash) = rastok::plan::decode(&package).unwrap();
    assert_eq!(*decoded, *compilation.plan);
    assert_eq!(hash, compilation.hash);
    let scenarios = rastok::lab::run_program(
        &decoded,
        hash,
        rastok::plan::GraphVersion(1),
        &compilation.labs[0],
        None,
    );
    assert_eq!(scenarios.len(), count);
    for run in scenarios {
        assert!(run.report.passed(), "{:?}", run.report);
    }
}

#[test]
fn bounded_string_literals_enter_nested_destinations_in_the_graph_and_lab() {
    assert_roundtrip_scenarios(
        include_str!("fixtures/language_0_2/nested-bounded-string-literals.rkg"),
        1,
    );
    assert_roundtrip_scenarios(
        include_str!("fixtures/language_0_2/bounded-string-map-keys.rkg"),
        1,
    );
}

#[test]
fn bounded_string_map_keys_are_checked_even_when_the_values_are_not_constant() {
    assert_roundtrip_scenarios(
        r#"
type Counts = map<string(3), long>
type R = struct { counts: Counts?, n: long }
graph app : App { input in: R; output out: Counts
  operator count { input in: R; output out: Counts
    on in { out = data.counts.orValue({"été": data.n}) }
  }
  in -> count -> out
}
lab L {
  scenario supplied { app.in = { counts = {"abc": 2}; n = 1 }
    expect app.out == {"abc": 2} }
  scenario fallback { app.in = { counts = null; n = 1 }
    expect app.out == {"été": 1} }
}"#,
        2,
    );
}

#[test]
fn bounded_string_literals_keep_their_context_in_alternatives_and_collections() {
    assert_roundtrip_scenarios(
        r#"
type R = struct { code: string(3)?, either: long | string(3), tags: map<string, array<string(3)?>> }
graph app : App {
  input in: R; output out: R
  operator choose { input in: R; output out: R
    on in { out = {
      code = data.code.orValue("été")
      either = data.code == null ? "été" : data.either
      tags = data.code == null ? { "a": data.tags[?"a"].orValue(["été", null]) } : data.tags
    } }
  }
  in -> choose -> out
}
lab L {
  scenario absent {
    app.in = { code = null; either = 1; tags = {:} }
    expect app.out == { code = "été"; either = "été"; tags = { "a": ["été", null] } }
  }
  scenario present {
    app.in = { code = "ab"; either = "é"; tags = { "a": ["a", null] } }
    expect app.out == { code = "ab"; either = "é"; tags = { "a": ["a", null] } }
  }
}"#,
        2,
    );
}

#[test]
fn bounded_string_literal_arms_can_share_a_union_with_its_other_branches() {
    assert_roundtrip_scenarios(
        r#"
type R = struct { code: string(3)?, either: long | string(3) }
graph app : App { input in: bool; output out: R
  operator select { input in: bool; output out: R
    on in { out = { code = data ? "été" : null; either = data ? 7 : "abc" } }
  }
  in -> select -> out
}
lab L {
  scenario first { app.in = true
    expect app.out == { code = "été"; either = 7 } }
  scenario second { app.in = false
    expect app.out == { code = null; either = "abc" } }
}"#,
        2,
    );
}

#[test]
fn bounded_string_refusals_distinguish_an_overlong_literal_from_an_unproven_value() {
    let catalog = ContractCatalog::try_m0().unwrap();
    for (target, value, reason) in [
        ("array<string(3)>", r#"["abcd"]"#, "exceeds 3 characters"),
        (
            "map<string(3), long>",
            r#"{"abcd": 1}"#,
            "exceeds 3 characters",
        ),
        (
            "map<string(3), long>",
            r#"data == "" ? {"abc": 1} : {"étés": 2}"#,
            "exceeds 3 characters",
        ),
        ("string(3)?", r#""abcd""#, "exceeds 3 characters"),
        ("long | string(3)", r#""abcd""#, "exceeds 3 characters"),
        ("string(3)", "data", "use `as?` and handle null"),
    ] {
        let source = format!(
            "graph app : App {{ input in: string; output out: {target}
               operator o {{ input in: string; output out: {target}; on in {{ out = {value} }} }}
               in -> o -> out }}"
        );
        let err = compile(&[&source], &catalog).unwrap_err();
        assert!(
            err.diagnostics()
                .iter()
                .any(|d| d.code().as_str() == "E-PORT-TYPE" && d.message().contains(reason)),
            "{target}, {value}: {err:?}"
        );
    }
}

#[test]
fn json_bindings_keep_their_variant_type_in_a_decoded_package() {
    let source = include_str!("fixtures/language_0_2/dynamic-json-binding-casts.rkg");
    assert_roundtrip_scenarios(source, 1);
    assert_roundtrip_scenarios(&source.replace(": variant = json!", " = json!"), 1);
}

#[test]
fn a_checked_numeric_cast_reads_the_value_without_changing_type_tests() {
    assert_roundtrip_scenarios(
        r#"
type Seen = struct { id: long?, small: uint?, was_long: bool }
graph app : App {
  input in: variant
  output out: Seen
  operator read { input in: variant; output out: Seen
    on in { out = { id = data as? long; small = data as? uint; was_long = data is long } }
  }
  in -> read -> out
}
lab inspection {
  scenario exact_string {
    app.in = json! "9007199254740993"
    expect app.out == { id = 9007199254740993; small = null; was_long = false }
  }
  scenario integer {
    app.in = json! 7
    expect app.out == { id = 7; small = 7; was_long = true }
  }
  scenario invalid_string {
    app.in = json! "01"
    expect app.out == { id = null; small = null; was_long = false }
  }
}"#,
        3,
    );
}

#[test]
fn json_numeric_strings_are_exact_only_in_declared_numeric_positions() {
    assert_roundtrip_scenarios(
        include_str!("fixtures/language_0_2/exact-numeric-json-strings.rkg"),
        2,
    );
}

#[test]
fn schemaless_json_numbers_choose_lossless_carriers_and_use_checked_casts() {
    assert_roundtrip_scenarios(
        include_str!("fixtures/language_0_2/dynamic-json-numbers.rkg"),
        3,
    );
    let diagnostics = compile(
        &[include_str!(
            "fixtures/language_0_2/refused-dynamic-json-numbers.rkg"
        )],
        &ContractCatalog::try_m0().unwrap(),
    )
    .unwrap_err();
    let messages: Vec<_> = diagnostics
        .diagnostics()
        .iter()
        .map(|d| d.message())
        .collect();
    for rounded in ["12345678901234568000000", "0.12345678901234568"] {
        assert!(
            messages
                .iter()
                .any(|m| m.contains(rounded) && m.contains("decimal or string")),
            "{messages:?}"
        );
    }
}

#[test]
fn free_scale_decimal_is_a_declared_type_and_the_lossless_peer() {
    assert_roundtrip_scenarios(
        include_str!("fixtures/language_0_2/free-scale-decimal.rkg"),
        1,
    );
    let err = compile(
        &["graph app : App { input in: number }"],
        &ContractCatalog::try_m0().unwrap(),
    )
    .unwrap_err();
    assert!(
        err.diagnostics()
            .iter()
            .any(|d| d.message().contains("`number` names no declared type"))
    );
}

#[test]
fn every_numeric_width_is_available_and_unsigned_literals_keep_the_smallest_width() {
    use rastok::{
        datatype::{DataType, IntegerType, IntegerWidth},
        expr,
    };
    assert_roundtrip_scenarios(include_str!("fixtures/language_0_2/numeric-widths.rkg"), 1);
    for (literal, width) in [
        ("7u", IntegerWidth::Bits32),
        ("4294967295u", IntegerWidth::Bits32),
        ("4294967296u", IntegerWidth::Bits64),
        ("18446744073709551615u", IntegerWidth::Bits64),
    ] {
        assert_eq!(
            expr::compile(literal, &expr::Signature::new()).unwrap().ty,
            DataType::Integer(IntegerType::Unsigned(width)),
            "{literal}"
        );
    }
    let catalog = ContractCatalog::try_m0().unwrap();
    for (name, value) in [
        ("sbyte", "128"),
        ("byte", "256"),
        ("short", "-32769"),
        ("ushort", "65536"),
        ("int", "2147483648"),
        ("uint", "4294967296u"),
        ("long", "9223372036854775808u"),
        ("ulong", "-1"),
        ("half", "65536"),
    ] {
        let source = format!(
            "graph app : App {{ input in: bool; output out: {name}; operator make {{ input in: bool; output out: {name}; on in {{ out = {value} }} }}; in -> make -> out }}"
        );
        let err = compile(&[&source], &catalog).unwrap_err();
        assert!(
            err.diagnostics()
                .iter()
                .any(|d| d.code().as_str() == "E-PORT-TYPE"),
            "{name}: {err:?}"
        );
    }
}

#[test]
fn a_half_rounds_arithmetic_and_renders_at_its_own_width() {
    assert_roundtrip_scenarios(
        r#"
graph app : App {
  input in: half
  output out: string
  operator divide { input in: half; output out: string; on in {
    val five: half = 5
    out = string(data / five)
  } }
  in -> divide -> out
}
lab L { scenario render {
  app.in = 0.5
  expect app.out == "0.1"
} }"#,
        1,
    );
}

#[test]
fn computed_receivers_project_the_selected_value_in_a_decoded_package() {
    assert_roundtrip_scenarios(
        r#"
type Shape = union { Box { side: int }, Dot {} }
graph app : App {
  input in: Shape
  output out: int
  operator read {
    input in: Shape
    output out: int
    on in { out = data is Box ? (data as Box).side : 0 }
  }
  in -> read -> out
}

lab L {
  scenario selected_case {
    app.in = Box { side = 9 }
    expect app.out == 9
    app.in = Dot {}
    expect app.out == 0
  }
}
"#,
        1,
    );
}

#[test]
fn optional_reads_distinguish_present_absent_and_a_present_null_field() {
    assert_roundtrip_scenarios(include_str!("fixtures/language_0_2/optional-reads.rkg"), 3);
}

#[test]
fn graph_struct_constants_remain_typed_in_optional_expressions() {
    let source = include_str!("fixtures/language_0_2/graph-struct-default.rkg");
    assert_roundtrip_scenarios(source, 2);
    // The same constant is a receiver and a projected field, not only a default.
    assert_roundtrip_scenarios(
        &source.replace("(data as? P).orValue(d).a", "(d as? P).?a.orValue(d.a)"),
        2,
    );
    // A nullable graph struct needs the declaration even when its selected
    // branch is null: the literal alone cannot establish the field type.
    for (value, answer) in [("{ a = 8 }", "8"), ("null", "7")] {
        let example = source
            .replace(
                "val d: P =",
                &format!("val opt: P? = {value}\n  val d: P ="),
            )
            .replace("(data as? P).orValue(d).a", "opt.?a.orValue(d.a)")
            .replace(
                "expect app.also == 7",
                &format!("expect app.also == {answer}"),
            );
        assert_roundtrip_scenarios(&example, 2);
    }
}

#[test]
fn graph_constant_fields_keep_their_declared_types_in_a_decoded_package() {
    let source = include_str!("fixtures/language_0_2/graph-struct-field.rkg");
    assert_roundtrip_scenarios(source, 1);
    assert_roundtrip_scenarios(&source.replace("val d: P =", "val d ="), 1);
    let fields = source
        .replace("type P = struct { a: int }", "type Inner = struct { a: int }\ntype P = struct { inner: Inner, ids: array<uint>, missing: int? }")
        .replace("val d: P = { a = 7 }", "val d: P = { inner = { a = 7 }; ids = []; missing = null }");
    for (projection, ty, expected) in [
        ("d.inner.a", "int", "7"),
        ("d.ids", "array<uint>", "[]"),
        ("d.missing", "int?", "null"),
        ("data + d.inner.a", "int", "8"),
    ] {
        let program = fields
            .replace("out = d.a", &format!("out = {projection}"))
            .replace("output out: int", &format!("output out: {ty}"))
            .replace(
                "expect app.out == 7",
                &format!("expect app.out == {expected}"),
            );
        assert_roundtrip_scenarios(&program, 1);
    }
}

#[test]
fn a_closed_policy_can_read_a_graph_field_without_a_handler_scope() {
    let source = include_str!("../../../examples/keyed-retry.rkg")
        .replace("graph agent_retry : App {",
            "type Settings = struct { attempts: int, ids: array<uint> }\ngraph agent_retry : App {\n  val settings: Settings = { attempts = 2; ids = [] }")
        .replace("Retry.attempts = 2", "Retry.attempts = settings.attempts");
    assert_roundtrip_scenarios(&source, 2);
}

#[test]
fn runtime_string_constructors_return_absence_only_for_malformed_input() {
    assert_roundtrip_scenarios(
        include_str!("fixtures/language_0_2/optional-conversions.rkg"),
        2,
    );
}

#[test]
fn optional_metadata_observes_both_routes() {
    let source = include_str!("fixtures/language_0_2/optional-metadata.rkg");
    assert_roundtrip_scenarios(source, 2);
    assert_roundtrip_scenarios(
        &source.replace("(meta.app.?id as? string)", "meta.app.?id"),
        2,
    );
}

#[test]
fn a_connector_setting_needs_compatible_types_on_every_producer_route() {
    let catalog = ContractCatalog::try_m0().unwrap();
    let source = r#"graph app : App {
      input a: string
      input b: string
      graph inner {
        connector file : File { mode = read; path = data as string }
        in -> file
        file.out -> nothing
        file.exit -> nothing
      }
      a -> inner
      b -> inner
    }"#;
    let built = compile(&[source], &catalog).unwrap();
    let bytes = rastok::plan::encode(&built.plan, &built.hash);
    assert_eq!(rastok::plan::decode(&bytes).unwrap().1, built.hash);
    for ty in ["int", "variant"] {
        let bad = source.replace("input b: string", &format!("input b: {ty}"));
        let refusal = compile(&[&bad], &catalog).unwrap_err();
        let diagnostics: Vec<_> = refusal
            .diagnostics()
            .iter()
            .filter(|d| d.code().as_str() == "E-EXPR")
            .collect();
        assert_eq!(diagnostics.len(), 1, "{refusal:?}");
        let d = diagnostics[0];
        assert!(
            d.message().contains("producer `b`") && d.message().contains("as?"),
            "{d:?}"
        );
        assert_eq!(&bad[d.spans()[0].range()], "data as string");
        // The guard establishes its own proof; it does not require agreeing producers.
        let guarded = bad.replace(
            "path = data as string",
            "path = data is string ? (data as string) : \"missing\"",
        );
        assert!(compile(&[&guarded], &catalog).is_ok());
    }
}

#[test]
fn unproven_reads_and_invalid_constants_refuse_at_check() {
    let catalog = ContractCatalog::try_m0().unwrap();
    for (source, count) in [
        (include_str!("fixtures/language_0_2/unproven-reads.rkg"), 8),
        (
            include_str!("fixtures/language_0_2/invalid-constant-conversions.rkg"),
            3,
        ),
    ] {
        let bag = compile(&[source], &catalog).unwrap_err();
        assert_eq!(bag.diagnostics().len(), count, "{bag:?}");
        assert!(bag.diagnostics().iter().all(|d| matches!(
            d.code().to_string().as_str(),
            "E-EXPR" | "E-PORT-TYPE"
        ) && d.phase()
            == rastok::diagnostics::Phase::Check));
    }
    // A reaction checks closed conversions just as a declaration does.
    for (value, ty) in [
        ("0.123456789 as float", "float"),
        ("duration(\"bad\")", "duration"),
    ] {
        let source = format!(
            "graph app : App {{ input in: int; output out: {ty}; operator o {{ input in: int; output out: {ty}; on in {{ out = {value} }} }}; in -> o -> out }}"
        );
        let err = compile(&[&source], &catalog).unwrap_err();
        assert_eq!(err.diagnostics().len(), 1, "{err:?}");
        let d = &err.diagnostics()[0];
        assert_eq!(d.code().as_str(), "E-EXPR", "{err:?}");
        assert_eq!(d.phase(), rastok::diagnostics::Phase::Check);
    }
}

#[test]
fn a_checked_float_conversion_keeps_the_displayed_value_in_a_decoded_package() {
    assert_roundtrip_scenarios(
        r#"graph app : App {
            input in: int; output out: string
            operator o { input in: int; output out: string; on in {
                val f = 0.1 as float
                out = string(f as double)
            } }
            in -> o -> out
        }
        lab numbers { scenario displayed {
            app.in = 1
            expect app.out == "0.1"
        } }"#,
        1,
    );
}

#[test]
fn string_member_functions_compare_strings_in_a_decoded_package() {
    assert_roundtrip_scenarios(include_str!("fixtures/language_0_2/string-search.rkg"), 2);
}

#[test]
fn numeric_literals_and_written_conversions_agree_on_all_three_float_paths() {
    let source = r#"graph numbers : App {
        input in: int; output out: string
        operator read { input in: int; output out: string; on in {
            val direct: float = DIRECT
            val cast = CAST as float
            out = string(direct) + "/" + string(cast)
        } }
        in -> read -> out
    }
    lab numbers { scenario agrees { app.in = 1
        expect app.out == "RESULT/RESULT"
    } }"#;
    for (literal, result) in [
        ("4.099999904632568359375", "4.1"),
        ("0.1", "0.1"),
        ("0.10000000149011612", "0.1"),
    ] {
        assert_roundtrip_scenarios(
            &source
                .replace("DIRECT", literal)
                .replace("CAST", literal)
                .replace("RESULT", result),
            1,
        );
    }
    for (literal, candidate) in [
        ("0.123456789", "0.12345679"),
        ("16777217", "16777216"),
        ("0.1000000015", "0.1"),
    ] {
        // Neither spelling can borrow the other's diagnostic.
        for (direct, cast, code) in [(literal, "0.1", "E-PORT-TYPE"), ("0.1", literal, "E-EXPR")] {
            let source = source.replace("DIRECT", direct).replace("CAST", cast);
            let bag = compile(&[&source], &ContractCatalog::try_m0().unwrap()).unwrap_err();
            assert!(
                bag.diagnostics().iter().any(|d| d.code().as_str() == code
                    && d.message().contains(literal)
                    && d.message().contains(candidate)),
                "{bag:?}"
            );
        }
        let optional = r#"graph numbers : App {
            input in: int; output out: float?
            operator read { input in: int; output out: float?; on in { out = LITERAL as? float } }
            in -> read -> out
        }
        lab numbers { scenario absent { app.in = 1
            expect app.out == null
        } }"#;
        assert_roundtrip_scenarios(&optional.replace("LITERAL", literal), 1);
    }
}

#[test]
fn an_exact_floating_literal_is_not_limited_to_the_number_coefficient() {
    // The exact binary64 value displayed as 0.1 has 55 fractional places.
    let source = r#"graph check : App {
        input in: int; output out: bool
        operator read { input in: int; output out: bool; on in {
            val direct: double = LITERAL
            out = direct == (LITERAL as double)
        } }
        in -> read -> out
    }
    lab check { scenario matches { app.in = 0
        expect app.out == true
    } }"#;
    let exact = "0.1000000000000000055511151231257827021181583404541015625";
    assert_roundtrip_scenarios(&source.replace("LITERAL", exact), 1);
    assert!(
        compile(
            &[&source.replace("LITERAL", &format!("{exact}1"))],
            &ContractCatalog::try_m0().unwrap(),
        )
        .is_err()
    );
}

#[test]
fn arithmetic_peers_type_an_unsigned_extreme_before_parsing_it_as_signed() {
    assert_roundtrip_scenarios(
        r#"graph unsigned : App {
        input in: ulong; output out: bool
        operator calc { input in: ulong; output out: bool; on in {
          val sums = 18446744073709551615 - data == data + 18446744073709551615
          out = sums && 18446744073709551615 * data == data * 18446744073709551615
        } }
        in -> calc -> out
    }
    lab unsigned { scenario at_zero { app.in = 0u
        expect app.out == true
    } }"#,
        1,
    );
}

#[test]
fn literals_use_their_numeric_destination_in_reactions_and_expectations() {
    assert_roundtrip_scenarios(
        include_str!("fixtures/language_0_2/contextual-numeric-literals.rkg"),
        1,
    );
    assert_roundtrip_scenarios(
        include_str!("fixtures/language_0_2/binary32-arithmetic.rkg"),
        2,
    );
}

#[test]
fn numeric_peers_and_casts_execute_in_a_decoded_package() {
    assert_roundtrip_scenarios(
        include_str!("fixtures/language_0_2/numeric-widening.rkg"),
        2,
    );
    assert_roundtrip_scenarios(
        include_str!("fixtures/language_0_2/checked-numeric-casts.rkg"),
        3,
    );
}

#[test]
fn lossy_numeric_conversions_name_both_types_and_the_rounded_float() {
    let source = include_str!("fixtures/language_0_2/refused-numeric-conversions.rkg");
    let bag = compile(&[source], &ContractCatalog::try_m0().unwrap()).unwrap_err();
    let ds = bag.diagnostics();
    assert_eq!(ds.len(), 10, "{bag:?}");
    for (d, parts) in ds.iter().zip([
        &["int", "ulong", "as?"][..],
        &["long", "double", "as?"],
        &["long", "double", "as?"],
        &["int", "float", "as?"],
        &["double", "int", "as?"],
        &["decimal", "int", "not defined on decimal"],
        &["1.5", "int"],
        &["-1", "uint"],
        &["float", "16777217", "16777216"],
        &["float", "0.123456789", "0.12345679"],
    ]) {
        assert!(parts.iter().all(|part| d.message().contains(part)), "{d:?}");
    }
}

#[test]
fn widened_union_branches_do_not_steal_existing_deliveries() {
    let source = r#"type Either = long | double
graph witness : App {
  input in: int; output out: Either
  operator wrap { input in: int; output out: Either; on in { out = data } }
  in -> wrap -> out
}
lab test { scenario present {
  app.in = 7
  expect app.out where data is long
} }"#;
    let catalog = ContractCatalog::try_m0().unwrap();
    let before = compile(&[source], &catalog).unwrap();
    assert_eq!(
        before.hash.to_string(),
        "56cf5ee6124c2283c3d90b8ef18e1dda57a71d023857af26e3ccab3c3e3bb108"
    );
    assert_roundtrip_scenarios(source, 1);
    assert_roundtrip_scenarios(&source.replace("long", "int"), 1);
    let ambiguous = source.replace("long | double", "double | decimal(12,2)");
    let bag = compile(&[&ambiguous], &catalog).unwrap_err();
    assert!(
        bag.diagnostics()
            .iter()
            .any(|d| d.code().as_str() == "E-PORT-TYPE"
                && ["several", "double", "decimal(12,2)"]
                    .iter()
                    .all(|part| d.message().contains(part))),
        "{bag:?}"
    );
}

#[test]
fn integer_literals_take_the_declared_type_without_changing_the_suffixed_plan() {
    let source = include_str!("fixtures/language_0_2/integer-destinations.rkg");
    let compilation = compile(&[source], &ContractCatalog::try_m0().unwrap()).unwrap();
    // A small unsigned literal is naturally uint. The declared ulong binding
    // retains its width on reads, whichever spelling initialized it.
    let explicit = source.replace("val start: ulong = 7", "val start: ulong = 7u");
    assert_eq!(
        compilation.hash,
        compile(&[&explicit], &ContractCatalog::try_m0().unwrap())
            .unwrap()
            .hash
    );
    assert_eq!(
        compilation.hash.to_string(),
        "36a8ca5841df7fcf01a72b6ec09b7cfdf9939640c4873bd9dae5a6396affc6c2"
    );
    assert_roundtrip_scenarios(source, 1);
}

#[test]
fn an_optional_integer_default_is_a_typed_literal_site() {
    let catalog = ContractCatalog::try_m0().unwrap();
    let source = r#"graph app : App {
      input in: array<ulong>; output out: ulong
      operator pick { input in: array<ulong>; output out: ulong
        on in { out = data[?0].orValue(3) } }
      in -> pick -> out
    }
    lab L { scenario fallback {
      app.in = []
      expect app.out == 3u
      app.in = [9u]
      expect app.out == 9u
    } }"#;
    assert_roundtrip_scenarios(source, 1);
    for literal in ["3", "18446744073709551615"] {
        let plain = source.replace("orValue(3)", &format!("orValue(({literal}))"));
        let suffixed = source.replace("orValue(3)", &format!("orValue({literal}u)"));
        let a = compile(&[&plain], &catalog).unwrap();
        let b = compile(&[&suffixed], &catalog).unwrap();
        assert_eq!(a.plan, b.plan);
        assert_eq!(a.hash, b.hash);
    }
    for (arg, code) in [
        ("-1", "E-PORT-TYPE"),
        ("18446744073709551616", "E-PORT-TYPE"),
        ("1 + 2", "E-EXPR"),
    ] {
        let bad = source.replace("orValue(3)", &format!("orValue({arg})"));
        let errors = compile(&[&bad], &catalog).unwrap_err();
        assert!(
            errors
                .diagnostics()
                .iter()
                .any(|d| d.code().as_str() == code),
            "{errors:?}"
        );
    }
}

#[test]
fn integer_peers_in_a_decoded_package() {
    let source = include_str!("fixtures/language_0_2/integer-peers.rkg");
    let baseline = compile(&[source], &ContractCatalog::try_m0().unwrap()).unwrap();
    assert_eq!(
        baseline.hash.to_string(),
        "ff0240830c750ffa5b3c1bce407eb1ea63dcc98308709498add9b3882a0850a3"
    );
    assert_roundtrip_scenarios(source, 1);
    // A field of a graph constant supplies the same peer type as an input.
    let constants = source
        .replace(
            "  operator o {",
            "  val limits: U = { u = 7; us = []; l = 9 }\n  operator o {",
        )
        .replace("data.", "limits.");
    assert_roundtrip_scenarios(&constants, 1);
    // The peer's condition needs contextual enum resolution before it has
    // an integer result. An operand must not depend on resolution order.
    assert_roundtrip_scenarios(
        r#"type Status = enum { Pending, Done }
type P = struct { s: Status, u: uint, v: uint }
graph app : App { input in: P; output out: bool
  operator o { input in: P; output out: bool
    on in { out = (data.s == Done ? data.u : data.v) == 7 } }
  in -> o -> out
}
lab L { scenario selected {
  app.in = { s = Done; u = 7u; v = 8u }
  expect app.out == true
} }"#,
        1,
    );
}

#[test]
fn an_optional_integer_meets_a_literal_in_a_decoded_package() {
    let source = include_str!("fixtures/language_0_2/optional-integer-peer.rkg");
    assert_roundtrip_scenarios(source, 1);
    let catalog = ContractCatalog::try_m0().unwrap();
    for (comparison, present, absent) in [
        ("data.ou == 7", true, false),
        ("7 == data.ou", true, false),
        ("data.ou != 7", false, true),
        ("7 != data.ou", false, true),
    ] {
        let source = source.replace("data.ou == 7", comparison).replace(
            "expect app.out == true",
            &format!("expect app.out == {present}\n    app.in = {{ u = 7; ou = null }}\n    expect app.out == {absent}"),
        );
        assert_roundtrip_scenarios(&source, 1);
        let suffixed = source.replace(comparison, &comparison.replace('7', "7u"));
        let plain = compile(&[&source], &catalog).unwrap();
        assert_eq!(plain.plan, compile(&[&suffixed], &catalog).unwrap().plan);
    }
}

#[test]
fn mixed_numeric_equality_refuses_in_both_directions_at_check() {
    use rastok::{datatype::DataType, expr};
    let sig = expr::Signature::new()
        .with("i", DataType::INT)
        .with("u", DataType::ULONG)
        .with("ou", DataType::ULONG.optional().unwrap())
        .with("oi", DataType::INT.optional().unwrap())
        .with("f", DataType::DOUBLE)
        .with("n", DataType::Number);
    for (left, right) in [("ou", "i"), ("oi", "u"), ("f", "u"), ("ou", "oi")] {
        for (a, b) in [(left, right), (right, left)] {
            for op in ["==", "!="] {
                let source = format!("{a} {op} {b}");
                let err = expr::compile(&source, &sig).expect_err(&source);
                assert!(
                    err.iter()
                        .any(|d| d.message.contains(&format!("`{op}` does not accept"))),
                    "{source}: {err:?}"
                );
            }
        }
    }
    for comparison in [
        "f == 7", "7 == f", "f != 7", "7 != f", "f == i", "i != f", "n == u", "u != n",
    ] {
        assert_eq!(expr::compile(comparison, &sig).unwrap().ty, DataType::Bool);
    }
}

#[test]
fn variant_numeric_equality_survives_transport() {
    assert_roundtrip_scenarios(
        include_str!("fixtures/language_0_2/variant-numeric-equality.rkg"),
        1,
    );
}

#[test]
fn exact_number_equality_is_independent_of_the_integer_carrier() {
    use expr::EvalValue::{Bool, Int, Null, Uint};
    use rastok::{datatype::DataType, expr};
    assert_roundtrip_scenarios(
        include_str!("fixtures/language_0_2/exact-number-equality.rkg"),
        1,
    );
    let sig = expr::Signature::new()
        .with("a", DataType::Number)
        .with("b", DataType::Number)
        .with("i", DataType::LONG);
    for (signed, unsigned, equal) in [
        (0, 0, true),
        (7, 7, true),
        (7, 8, false),
        (i64::MAX, i64::MAX as u64, true),
        (i64::MAX, (i64::MAX as u64) + 1, false),
        (-1, u64::MAX, false),
        ((1_i64 << 53) + 1, 1_u64 << 53, false),
    ] {
        let values = std::collections::BTreeMap::from([
            ("a".into(), Uint(unsigned)),
            ("b".into(), Int(signed)),
            ("i".into(), Int(signed)),
        ]);
        for (a, b) in [("a", "b"), ("b", "a"), ("a", "i"), ("i", "a")] {
            for (op, expected) in [("==", equal), ("!=", !equal)] {
                let source = format!("{a} {op} {b}");
                let tree = expr::compile(&source, &sig).unwrap();
                assert_eq!(
                    expr::eval(&tree, &values).unwrap(),
                    Bool(expected),
                    "{source}: {signed}, {unsigned}"
                );
            }
        }
    }
    let sig = expr::Signature::new()
        .with("a", DataType::Number.optional().unwrap())
        .with("b", DataType::Number);
    for (value, equal) in [(Null, false), (Uint(7), true)] {
        let values = std::collections::BTreeMap::from([("a".into(), value), ("b".into(), Int(7))]);
        for (op, expected) in [("==", equal), ("!=", !equal)] {
            let tree = expr::compile(&format!("a {op} b"), &sig).unwrap();
            assert_eq!(expr::eval(&tree, &values).unwrap(), Bool(expected));
        }
    }
}

fn number_scenario(bindings: &str, output: &str, expression: &str, expected: &str) {
    let source = format!(
        r#"{bindings}
type Row = struct {{ u: uint, i: int, ns: array<decimal> }}
graph app : App {{
  input in: Row; output out: {output}
  operator o {{ input in: Row; output out: {output}
    on in {{ out = {expression} }} }}
  in -> o -> out
}}
lab L {{ scenario same_value {{
  app.in = {{ u = 7u; i = 7; ns = [7] }}
  expect app.out == {expected}
}} }}"#
    );
    assert_roundtrip_scenarios(&source, 1);
}

#[test]
fn number_equality_in_two_constructed_lists() {
    number_scenario(
        "",
        "bool",
        "[data.u as decimal] == [data.i as decimal]",
        "true",
    );
}

#[test]
fn number_equality_in_a_constructed_and_a_received_list() {
    number_scenario("", "bool", "[data.u as decimal] == data.ns", "true");
}

#[test]
fn number_expectation_compares_a_converted_payload_by_value() {
    number_scenario("", "decimal", "data.u as decimal", "7");
}

#[test]
fn number_expectation_compares_an_annotated_binding_by_value() {
    number_scenario("val seven: decimal = 7u", "decimal", "seven", "7");
}

#[test]
fn number_equality_in_structs_and_map_values_agrees_with_lab_patterns() {
    assert_roundtrip_scenarios(
        r#"
type Basket = struct { qty: decimal, items: map<string, decimal> }
type Pair = struct { a: Basket, b: Basket }
graph app : App {
  input in: Pair; output same: bool; output different: bool; output value: Basket
  operator o { input in: Pair; output same: bool; output different: bool; output value: Basket
    on in { same = data.a == data.b; different = data.a.items != data.b.items; value = data.a } }
  in -> o; o.same -> same; o.different -> different; o.value -> value
}
lab L { scenario nested {
  app.in = { a = { qty = 7u; items = { "one": decimal("7.00") } }; b = { qty = decimal("7.0"); items = { "one": 7 } } }
  expect app.same == true
  expect app.different == false
  expect app.value == { qty = decimal("7.0"); items = { "one": 7u } }
  expect app.value == { data.qty = 7 }
  expect app.value where data.qty == decimal("7.00")
  app.in = { a = { qty = 7; items = { "one": 7 } }; b = { qty = 7; items = { "other": 7 } } }
  expect app.same == false
  expect app.different == true
} }
"#,
        1,
    );
}

#[test]
fn number_equality_preserves_rendering_and_declared_decimal_scales() {
    assert_roundtrip_scenarios(
        r#"
type D1 = decimal(8,1)
type D2 = decimal(8,2)
type Row = struct { n: decimal, m: decimal, d1: D1, d2: D2 }
graph app : App {
  input in: Row; output same: bool; output a: string; output b: string; output fixed: bool
  operator o { input in: Row; output same: bool; output a: string; output b: string; output fixed: bool
    on in { same = data.n == data.m; a = string(data.n); b = string(data.m); fixed = data.d1 == data.d2 } }
  in -> o; o.same -> same; o.a -> a; o.b -> b; o.fixed -> fixed
}
lab L { scenario scales {
  app.in = { n = decimal("7.0"); m = decimal("7.00"); d1 = decimal("7.0") as D1; d2 = decimal("7.00") as D2 }
  expect app.same == true
  expect app.a == "7.0"
  expect app.b == "7.00"
  expect app.fixed == true
} }
"#,
        1,
    );
}

#[test]
fn two_declared_scales_compare_values_without_changing_their_rendering() {
    assert_roundtrip_scenarios(
        r#"type A = decimal(10,2)
type B = decimal(10,3)
type Row = struct { a: A, b: B }
graph scales : App {
  input in: Row; output eq: bool; output ne: bool; output text: string
  operator compare { input in: Row; output eq: bool; output ne: bool; output text: string
    on in { eq = data.a == data.b && [data.b] == [data.a]
      ne = data.b != data.a
      text = string(data.a) + "/" + string(data.b)
    }
  }
  in -> compare; compare.eq -> eq; compare.ne -> ne; compare.text -> text
}
lab scales {
  scenario equivalent {
    app.in = { a = 19.90; b = 19.900 }
    expect app.eq == true
    expect app.ne == false
    expect app.text == "19.90/19.900"
  }
  scenario different {
    app.in = { a = 19.90; b = 19.901 }
    expect app.eq == false
    expect app.ne == true
    expect app.text == "19.90/19.901"
  }
}"#,
        2,
    );
}

#[test]
fn decimal_equality_does_not_need_a_seventy_six_digit_coefficient() {
    assert_roundtrip_scenarios(
        r#"type Whole = decimal(38,0)
type Fraction = decimal(38,38)
type Pair = struct { a: Whole, b: Fraction }
graph scales : App {
  input in: Pair; output out: bool
  operator compare { input in: Pair; output out: bool
    on in { out = data.a == data.b && !(data.b != data.a) } }
  in -> compare -> out
}
lab test { scenario zero {
  app.in = { a = decimal("0") as Whole; b = decimal("0") as Fraction }
  expect app.out == true
} }"#,
        1,
    );
}

#[test]
fn a_declared_number_receives_each_member_even_without_a_fixed_decimal_peer() {
    assert_roundtrip_scenarios(
        r#"type Big = decimal(38,0)
type Mid = decimal(30,10)
type Frac = decimal(38,38)
type Row = struct { b: bool, big: Big, mid: Mid, frac: Frac, l: long, opt: Big? }
graph app : App {
  input in: Row; output a: array<decimal>; output b: array<decimal>
  output pick: decimal; output named: map<string,decimal>; output fallback: decimal
  operator choose {
    input in: Row; output a: array<decimal>; output b: array<decimal>
    output pick: decimal; output named: map<string,decimal>; output fallback: decimal
    on in {
      val xs: array<decimal> = [data.big, data.mid]
      val ys: array<decimal> = [data.l, data.frac]
      val n: decimal = data.b ? data.big : data.frac
      val by_name: map<string,decimal> = { "whole": data.big, "fraction": data.frac }
      val selected: decimal = data.opt.orValue(data.frac)
      a = xs; b = ys; pick = n; named = by_name; fallback = selected
    }
  }
  in -> choose; choose.a -> a; choose.b -> b; choose.pick -> pick
  choose.named -> named; choose.fallback -> fallback
}
lab test { scenario both_branches {
  app.in = { b = true; big = 19; mid = 1.25; frac = 0.5; l = 7; opt = 23 }
  expect app.a == [19, 1.25]
  expect app.b == [7, 0.5]
  expect app.pick == 19
  expect app.named == { "whole": 19, "fraction": 0.5 }
  expect app.fallback == 23
  app.in = { b = false; big = 19; mid = 1.25; frac = 0.5; l = 7; opt = null }
  expect app.pick == 0.5
  expect app.fallback == 0.5
} }"#,
        1,
    );
}

#[test]
fn a_single_numeric_value_is_not_reported_as_a_collection_member() {
    let source = r#"type Row = struct { d: double }
graph app : App {
  input in: Row; output out: long
  operator pick { input in: Row; output out: long; on in { out = data.d } }
  in -> pick -> out
}"#;
    let errors = compile(&[source], &ContractCatalog::try_m0().unwrap()).unwrap_err();
    let diagnostic = errors
        .diagnostics()
        .iter()
        .find(|d| d.code().as_str() == "E-PORT-TYPE")
        .unwrap();
    let message = diagnostic.message();
    assert!(
        !message.contains("member")
            && ["data.d", "double", "long", "as?"]
                .iter()
                .all(|s| message.contains(s)),
        "{message}"
    );
}

#[test]
fn a_declared_long_names_the_member_that_may_not_fit() {
    let catalog = ContractCatalog::try_m0().unwrap();
    for (ty, value, member) in [
        ("long", "data.b ? data.u : data.i", "data.u"),
        ("long", "data.b ? data.i : data.u", "data.u"),
        ("array<long>", "[data.u, data.i]", "data.u"),
        (
            "map<string,long>",
            r#"{ "i": data.i, "u": data.u }"#,
            "data.u",
        ),
        ("long", "data.oi.orValue(data.u)", "data.u"),
        ("long", "data.ou.orValue(data.i)", "data.ou"),
    ] {
        let source = format!(
            "type Row = struct {{ b: bool, u: ulong, i: int, oi: int?, ou: ulong? }}
            graph app : App {{ input in: Row; output out: {ty};
              operator choose {{ input in: Row; output out: {ty};
                on in {{ val x: {ty} = {value}; out = x }} }}
              in -> choose -> out }}"
        );
        let bag = compile(&[&source], &catalog).unwrap_err();
        assert!(
            bag.diagnostics()
                .iter()
                .any(|d| d.code().as_str() == "E-PORT-TYPE"
                    && [member, "ulong", "long", "as?"]
                        .iter()
                        .all(|part| d.message().contains(part))),
            "{value}: {bag:?}"
        );
    }
}

#[test]
fn a_declared_default_preserves_the_written_literal_and_selected_scale() {
    let source = r#"type A = decimal(10,1)
type B = decimal(10,2)
type Row = struct { a: A, b: B, opt: uint? }
graph app : App {
  input in: Row; output pick: string; output fallback: string; output signed: decimal
  operator choose { input in: Row; output pick: string; output fallback: string; output signed: decimal
    on in {
      val selected: decimal = data.opt == null ? data.a : data.b
      val fallback_value: decimal = (data.opt).orValue(0.10000000000000000001)
      signed = data.opt.orValue(-1)
      pick = string(selected); fallback = string(fallback_value)
    }
  }
  in -> choose; choose.pick -> pick; choose.fallback -> fallback; choose.signed -> signed
}
lab test { scenario keep_the_value {
  app.in = { a = 1.0; b = 1.00; opt = null }
  expect app.pick == "1.0"
  expect app.fallback == "0.10000000000000000001"
  expect app.signed == -1
  app.in = { a = 1.0; b = 1.00; opt = 7 }
  expect app.pick == "1.00"
  expect app.fallback == "7"
  expect app.signed == 7
} }"#;
    assert_roundtrip_scenarios(source, 1);
    assert_roundtrip_scenarios(
        &source.replace(
            "data.opt.orValue(-1)",
            "data.opt == null ? -1 : data.opt.orValue(0u)",
        ),
        1,
    );
}

#[test]
fn an_optional_float_and_a_literal_default_use_their_common_width() {
    assert_roundtrip_scenarios(
        r#"graph defaults : App {
  input in: float?; output out: string
  operator read { input in: float?; output out: string
    on in { out = string(data.orValue(0.123456789)) }
  }
  in -> read -> out
}
lab defaults { scenario present_and_absent {
  app.in = 0.1
  expect app.out == "0.1"
  app.in = null
  expect app.out == "0.123456789"
} }"#,
        1,
    );
}

#[test]
fn number_equality_respects_optional_and_tagged_cases() {
    assert_roundtrip_scenarios(
        r#"
type Qty = union { Seen { n: decimal? }, Saved { n: decimal? } }
type Pair = struct { lhs: Qty, rhs: Qty }
graph app : App {
  input in: Pair; output same: bool; output seen: Qty
  operator o { input in: Pair; output same: bool; output seen: Qty
    on in { same = data.lhs == data.rhs; seen = data.lhs } }
  in -> o; o.same -> same; o.seen -> seen
}
lab L { scenario branches {
  app.in = { lhs = Seen { n = 7u }; rhs = Seen { n = decimal("7.00") } }
  expect app.same == true
  expect app.seen == Seen { n = 7 }
  app.in = { lhs = Seen { n = null }; rhs = Seen { n = 0 } }
  expect app.same == false
  expect app.seen == Seen { n = null }
  app.in = { lhs = Seen { n = 7 }; rhs = Saved { n = 7 } }
  expect app.same == false
} }
"#,
        1,
    );
}

#[test]
fn exact_number_equality_does_not_change_canonical_keys() {
    use rastok::datatype::{DataType, DecimalType, MapType};
    use rastok::instance::{InstanceAddress, Segment};
    use rastok::value::{Value, ValueDefect};
    use std::hash::{DefaultHasher, Hash, Hasher};

    let scope = rastok::node::OwnerPath::new(["account"]).unwrap();
    let address = |ty: DataType, value: Value| {
        InstanceAddress::new(
            &scope,
            &[Segment::SelectedKey {
                scope: scope.clone(),
                ty,
                value,
            }],
        )
    };
    assert!(MapType::new(DataType::Number, DataType::Bool).is_err());
    assert!(address(DataType::Number, Value::Uint(7)).is_err());
    assert_ne!(
        address(DataType::INT, Value::Int(7)).unwrap(),
        address(DataType::UINT, Value::Uint(7)).unwrap()
    );

    // Both integers can be narrowed to one admitted exact key domain.
    // The duplicate-key check and the instance-address hash see one key.
    let ty = DataType::Decimal(DecimalType::new(20, 0).unwrap());
    let left = ty.narrow(Value::Int(7), None).unwrap();
    let right = ty.narrow(Value::Uint(7), None).unwrap();
    let duplicate = Value::KeyedMap(vec![
        (left.clone(), Value::Null),
        (right.clone(), Value::Null),
    ]);
    assert!(matches!(
        duplicate.check_consistency().unwrap_err().defect,
        ValueDefect::DuplicateMapKey(_)
    ));
    let a = address(ty.clone(), left).unwrap();
    let b = address(ty, right).unwrap();
    let hash = |addr: &InstanceAddress| {
        let mut hasher = DefaultHasher::new();
        addr.hash(&mut hasher);
        hasher.finish()
    };
    assert_eq!(a, b);
    assert_eq!(a.as_bytes(), b.as_bytes());
    assert_eq!(hash(&a), hash(&b));
}

#[test]
fn numeric_equality_preserves_compatible_widths_and_exact_numbers() {
    use rastok::{datatype::DataType, expr};
    let sig = expr::Signature::new()
        .with("d", DataType::DOUBLE)
        .with("f", DataType::FLOAT)
        .with("l", DataType::LONG)
        .with("i", DataType::INT)
        .with("n", DataType::Number);
    let values = std::collections::BTreeMap::from([
        ("f".into(), expr::EvalValue::Double(7.0)),
        ("d".into(), expr::EvalValue::Double(7.0)),
        ("l".into(), expr::EvalValue::Int(7)),
        ("i".into(), expr::EvalValue::Int(7)),
        ("n".into(), expr::EvalValue::Int(7)),
    ]);
    for (a, b) in [("d", "f"), ("l", "i"), ("n", "i"), ("n", "l")] {
        for (left, right) in [(a, b), (b, a)] {
            for (op, expected) in [("==", true), ("!=", false)] {
                let tree = expr::compile(&format!("{left} {op} {right}"), &sig).unwrap();
                assert_eq!(
                    expr::eval(&tree, &values).unwrap(),
                    expr::EvalValue::Bool(expected)
                );
            }
        }
    }
}

#[test]
fn integer_comparisons_contextualize_only_whole_literals_on_either_side() {
    use rastok::{datatype::DataType, expr};
    let sig = expr::Signature::new()
        .with("u", DataType::ULONG)
        .with("i", DataType::INT);
    let values = std::collections::BTreeMap::from([("u".into(), expr::EvalValue::Uint(7))]);
    // Expected results for (7 vs 7), (7 vs MAX), and (MAX vs 7).
    for (op, equal, less, greater) in [
        ("==", true, false, false),
        ("!=", false, true, true),
        ("<", false, true, false),
        ("<=", true, true, false),
        (">", false, false, true),
        (">=", true, false, true),
    ] {
        for (literal, left, right) in [("7", equal, equal), ("18446744073709551615", less, greater)]
        {
            for (source, answer) in [
                (format!("u {op} {literal}"), left),
                (format!("{literal} {op} u"), right),
            ] {
                let tree = expr::compile(&source, &sig).unwrap();
                let explicit = source.replace(literal, &format!("{literal}u"));
                assert_eq!(tree, expr::compile(&explicit, &sig).unwrap(), "{source}");
                assert_eq!(
                    expr::eval(&tree, &values).unwrap(),
                    expr::EvalValue::Bool(answer),
                    "{source}"
                );
            }
        }
        for (lhs, rhs) in [
            ("i", "u"),
            ("u", "i"),
            ("u", "(i + 1)"),
            ("u", "-1"),
            ("-1", "u"),
        ] {
            let source = format!("{lhs} {op} {rhs}");
            assert!(expr::compile(&source, &sig).is_err(), "{source}");
        }
    }
    assert_eq!(expr::compile("u + 7", &sig).unwrap().ty, DataType::ULONG);
}

#[test]
fn either_conditional_arm_can_supply_the_integer_type() {
    use rastok::{datatype::DataType, expr};
    for (ty, literal) in [
        (DataType::LONG, "1"),
        (DataType::LONG, "-9223372036854775808"),
        (DataType::ULONG, "18446744073709551615"),
    ] {
        let sig = expr::Signature::new().with("n", ty.clone());
        for arms in [format!("n : {literal}"), format!("{literal} : n")] {
            let source = format!("true ? {arms}");
            assert_eq!(expr::compile(&source, &sig).unwrap().ty, ty, "{source}");
        }
    }
}

#[test]
fn integer_limits_apply_to_the_literal_not_to_a_computed_value() {
    let catalog = ContractCatalog::try_m0().unwrap();
    for (ty, low, high, below, above) in [
        (
            "int",
            "-2147483648",
            "2147483647",
            "-2147483649",
            "2147483648",
        ),
        (
            "long",
            "-9223372036854775808",
            "9223372036854775807",
            "-9223372036854775809",
            "9223372036854775808",
        ),
        ("uint", "0", "4294967295", "-1", "4294967296"),
        (
            "ulong",
            "0",
            "18446744073709551615",
            "-1",
            "18446744073709551616",
        ),
    ] {
        let graph = |literal: &str| {
            format!(
                "graph app : App {{ input in: int; output out: {ty}; operator pick {{ input in: int; output out: {ty}; var n: {ty} = {literal}; on in {{ n = {literal}; out = n }} }}; in -> pick -> out }}"
            )
        };
        for good in [low, high] {
            let plan = compile(&[&graph(good)], &catalog).unwrap();
            rastok::plan::decode(&rastok::plan::encode(&plan.plan, &plan.hash)).unwrap();
        }
        for bad in [below, above] {
            let errors = compile(&[&graph(bad)], &catalog).unwrap_err();
            assert!(
                errors
                    .diagnostics()
                    .iter()
                    .any(|d| d.code().to_string() == "E-PORT-TYPE"
                        && [bad, low, high].iter().all(|s| d.message().contains(s))),
                "{errors:?}"
            );
        }
    }
    let bad = "graph app : App { input in: int; output out: uint; operator o { input in: int; output out: uint; on in { out = data + 1 } }; in -> o -> out }";
    let errors = compile(&[bad], &catalog).unwrap_err();
    assert!(
        errors
            .diagnostics()
            .iter()
            .any(|d| d.code().to_string() == "E-PORT-TYPE")
    );
}
