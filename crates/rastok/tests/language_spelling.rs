//! Public spellings: source names may change without renumbering a plan.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rastok::compiler::compile;
use rastok::connector::contract::ContractCatalog;

#[test]
fn malformed_constructor_arguments_are_reported_as_strings() {
    let catalog = ContractCatalog::try_m0().unwrap();
    for (constructor, reason) in [
        ("timestamp", "the string is not a valid UTC timestamp"),
        ("duration", "the string is not a valid duration"),
        ("decimal", "the string is not an exact decimal"),
    ] {
        let source =
            format!(r#"graph app : App {{ val invalid = {constructor}("bad"); in -> out }}"#);
        let bag = compile(&[&source], &catalog).unwrap_err();
        assert!(
            bag.diagnostics()
                .iter()
                .any(|d| d.message().contains(reason)),
            "{constructor}: {:?}",
            bag.diagnostics()
        );
    }
}

#[test]
fn mismatched_package_pins_keep_their_nested_diagnostic_type_names() {
    use rastok::{datatype::DataType, node::Port, plan::PlanValidationError};

    let error = PlanValidationError::MismatchedEdgePins {
        port: Port::new("in").unwrap(),
        expected: DataType::array(DataType::BoundedString(3)),
        found: DataType::String,
    };
    assert_eq!(
        error.to_string(),
        "invalid plan: `in` is pinned to array<string(3)>, its source to string"
    );
}

#[test]
fn a_codec_refusal_keeps_its_category_without_printing_the_string() {
    let data = rastok::envelope::Data::materialized(rastok::value::Value::String("private".into()));
    assert_eq!(
        rastok::connector::stdlib::bytes_payload(&data).unwrap_err(),
        "the bytes codec requires array<byte>; the request data is string"
    );
}

#[test]
fn lab_diagnostic_details_keep_their_spelling_inside_collections() {
    let source = r#"graph app : App { input in: string; output out: string; in -> out }
lab L {
  scenario wrong_origin { origin = "String(\"do not edit\")" }
  scenario wrong_advance { advance ["a", "String"] }
}"#;
    let catalog = ContractCatalog::try_m0().unwrap();
    let bag = compile(&[source], &catalog).unwrap_err();
    let details: Vec<_> = bag
        .diagnostics()
        .iter()
        .flat_map(|d| d.fields())
        .filter_map(|(name, value)| (*name == "detail").then_some(value.as_str()))
        .collect();
    assert_eq!(
        details,
        [r#""String(\"do not edit\")""#, r#"["a", "String"]"#]
    );
}

#[test]
fn language_diagnostics_do_not_export_rust_category_names() {
    use rastok::envelope::Data;
    use rastok::value::Value;
    use rastok::{datatype::DataType, node::Port, plan::PlanValidationError};

    let pins = PlanValidationError::MismatchedEdgePins {
        port: Port::new("sink").unwrap(),
        expected: DataType::array(DataType::BoundedString(3)),
        found: DataType::String,
    }
    .to_string();
    let codec = rastok::connector::stdlib::bytes_payload(&Data::materialized(Value::String(
        "redaction-witness".into(),
    )))
    .unwrap_err();
    let catalog = ContractCatalog::try_m0().unwrap();
    let bag = compile(
        &[r#"graph app : App { in -> out }
lab L { scenario bad { advance ["sample"] } }"#],
        &catalog,
    )
    .unwrap_err();
    let detail = bag
        .diagnostics()
        .iter()
        .flat_map(|d| d.fields())
        .find(|(key, _)| *key == "detail")
        .unwrap()
        .1
        .as_str();
    for message in [pins.as_str(), &codec, detail] {
        for forbidden in [
            "Text",
            "BoundedString",
            "ArrayType",
            "String(",
            "redaction-witness",
        ] {
            assert!(!message.contains(forbidden), "{message}");
        }
    }
}

#[test]
fn lifetime_names_and_one_max_preserve_the_five_numeric_kinds() {
    let source = r#"graph app : App {
  input in: string
  output aged: string
  output boxed: string
  output quiet: string
  output single: int
  operator by_age {
    input in: string
    output out: string
    lifetime = { kind = age; max = duration("5m") }
    on in { out = nothing }
    on stop { out = "age closed" }
  }
  operator by_slot {
    input in: string
    output out: string
    lifetime = { kind = slot; max = duration("5m") }
    on in { out = nothing }
    on stop { out = "slot closed" }
  }
  operator by_idle {
    input in: string
    output out: string
    lifetime = { kind = idle; max = duration("5m") }
    on in { out = nothing }
    on stop { out = "idle closed" }
  }
  operator by_once {
    input in: string
    output out: int
    lifetime = { kind = once }
    var seen: int = 0
    on in {
      seen = seen + 1
      out = seen
    }
  }
  in -> by_age
  in -> by_slot
  in -> by_idle
  in -> by_once
  by_age.out -> aged
  by_slot.out -> boxed
  by_idle.out -> quiet
  by_once.out -> single
}
lab L {
  scenario the_same_five_minutes_end_at_three_different_times {
    advance duration("2m")
    app.in = "a"
    expect app.single == 1
    advance duration("2m59s")
    expect app.boxed == nothing
    advance duration("2s")
    expect app.boxed == "slot closed"
    expect app.aged == nothing
    app.in = "b"
    expect app.single == 1
    advance duration("2m")
    expect app.aged == "age closed"
    expect app.quiet == nothing
    advance duration("3m1s")
    expect app.quiet == "idle closed"
  }
}
"#;
    let catalog = ContractCatalog::try_m0().unwrap();
    let compilation = compile(&[source], &catalog).unwrap();
    assert_eq!(
        compilation.hash.to_string(),
        "74a24f9a72863deb60b009b164e177eb5cf77dd8e59d495f3c3db0eb290ab5fb"
    );
    let bytes = rastok::plan::encode(&compilation.plan, &compilation.hash);
    let (decoded, hash) = rastok::plan::decode(&bytes).unwrap();
    assert_eq!(*decoded, *compilation.plan);
    assert_eq!(hash, compilation.hash);
    let runs = rastok::lab::run_program(
        &decoded,
        hash,
        rastok::plan::GraphVersion(1),
        &compilation.labs[0],
        None,
    );
    assert_eq!(runs.len(), 1);
    assert!(runs[0].report.passed(), "{:?}", runs[0].report);
}

#[test]
fn lifetime_refuses_old_kinds_and_fields_without_changing_other_sheets() {
    let catalog = ContractCatalog::try_m0().unwrap();
    let program = |sheet: &str| {
        format!(
            "graph app : App {{ operator o {{ lifetime = {{ {sheet} }}\n on in {{ out = . }} }}\n in -> o -> out }}"
        )
    };
    for kind in ["fixed", "tumbling", "single_pass"] {
        let source = program(&format!("kind = {kind}"));
        let bag = compile(&[&source], &catalog).unwrap_err();
        let d = bag
            .diagnostics()
            .iter()
            .find(|d| d.code().as_str() == "E-INSTANCE")
            .unwrap();
        assert_eq!(
            d.message(),
            format!(
                "unknown lifetime kind `{kind}`; expected persistent, idle, age, slot, or once"
            )
        );
        assert_eq!(&source[d.spans()[0].range()], kind);
    }
    for (sheet, text, at) in [
        (
            "kind = idle; after = duration(\"1s\")",
            "has no `after` field",
            "after",
        ),
        (
            "kind = slot; every = duration(\"1s\")",
            "has no `every` field",
            "every",
        ),
        (
            "kind = once; max = duration(\"1s\")",
            "has no `max` field",
            "max",
        ),
        (
            "kind = persistent; max = duration(\"1s\")",
            "has no `max` field",
            "max",
        ),
        ("kind = age; max = duration(\"0s\")", "positive", "max"),
        ("kind = idle", "requires `max`", "lifetime"),
    ] {
        let source = program(sheet);
        let bag = compile(&[&source], &catalog).unwrap_err();
        let d = bag
            .diagnostics()
            .iter()
            .find(|d| d.code().as_str() == "E-INSTANCE" && d.message().contains(text))
            .expect(sheet);
        assert!(source[d.spans()[0].range()].starts_with(at), "{d:?}");
    }
}

#[test]
fn the_string_reader_builds_a_literal_and_its_old_name_is_unknown() {
    let catalog = ContractCatalog::try_m0().unwrap();
    let program = |value: &str| {
        format!(
            "graph app : App {{ input in: string\n output out: string\n operator o {{ input in: string\n output out: string\n val banner = {value}\n on in {{ out = banner }} }}\n in -> o -> out }}"
        )
    };
    let literal = compile(&[&program("\" received \"")], &catalog).unwrap();
    let verbatim = compile(&[&program("string! { received }")], &catalog).unwrap();
    assert_eq!(literal.hash, verbatim.hash);
    let source = program("text! { received }");
    let bag = compile(&[&source], &catalog).unwrap_err();
    let error = bag
        .diagnostics()
        .iter()
        .find(|d| d.code().as_str() == "E-RESOLVE-UNKNOWN")
        .unwrap();
    assert_eq!(
        error.message(),
        "`text` names no registered tagged frontend"
    );
    assert_eq!(&source[error.spans()[0].range()], "text");
}

#[test]
fn the_string_codec_scenario_preserves_the_verbatim_banner() {
    let source = r#"type Note = struct { text: string, banner: string }
graph app : App {
  input in: string
  output out: Note
  output ended: int
  connector notes : HttpClient {
    url = "https://notes.example.test/echo"
    method = "POST"
    codec = string
    timeout = duration("5s")
    behavior = deterministic
  }
  operator wrap {
    input in: string
    output out: Note
    val text = string! { received }
    on in { out = { text = data; banner = text } }
  }
  operator code {
    input in: HttpClientExit
    output out: int
    on in match {
      data is Completed => out = data.status
      _ => out = 0
    }
  }
  in -> notes
  notes.out -> wrap -> out
  notes.exit -> code -> ended
}
lab L {
  mock notes {
    on in {
      out = "pong"
      exit = Completed { status = 200 }
    }
  }
  scenario s {
    app.in = "ping"
    expect app.out == { text = "pong"; banner = " received " }
    expect app.ended == 200
  }
}
"#;
    let catalog = ContractCatalog::try_m0().unwrap();
    let compilation = compile(&[source], &catalog).unwrap();
    assert_eq!(
        compilation.hash.to_string(),
        "9087a88ab6d88069f696a8c08ffe362b0d1a47afc3dbe1130148988ad59ce387"
    );
    let runs = rastok::lab::run_program(
        &compilation.plan,
        compilation.hash,
        rastok::plan::GraphVersion(1),
        &compilation.labs[0],
        None,
    );
    assert_eq!(runs.len(), 1);
    assert!(runs[0].report.passed(), "{:?}", runs[0].report);
}

#[test]
fn string_spells_the_existing_character_type_and_text_is_a_free_name() {
    let catalog = ContractCatalog::try_m0().unwrap();
    let source = r#"
type Greeting = struct { name: string }
graph app : App {
  input in: string
  output out: Greeting
  operator greet {
    input in: string
    output out: Greeting
    on in { out = { name = data } }
  }
  in -> greet -> out
}
lab L { scenario s {
  app.in = "Ada"
  expect app.out == { name = "Ada" }
} }
"#;
    let old = source.replace("string", "text");
    let alias = format!("type text = string\n{old}");
    for program in [source, alias.as_str()] {
        let compilation = compile(&[program], &catalog).unwrap();
        assert_eq!(
            compilation.hash.to_string(),
            "af777f37a5b2e37c93bcbe68bf9e2f97afe86bb012f14612b99338e0c767d953"
        );
        let runs = rastok::lab::run_program(
            &compilation.plan,
            compilation.hash,
            rastok::plan::GraphVersion(1),
            &compilation.labs[0],
            None,
        );
        assert_eq!(runs.len(), 1);
        assert!(runs[0].report.passed(), "{:?}", runs[0].report);
    }
    let reserved = format!("type string = int\n{source}");
    for (program, code, name) in [
        (&old, "E-RESOLVE-UNKNOWN", "text"),
        (&reserved, "E-NAME-RESERVED", "string"),
    ] {
        let bag = compile(&[program], &catalog).unwrap_err();
        let error = bag
            .diagnostics()
            .iter()
            .find(|d| d.code().as_str() == code)
            .expect(code);
        assert_eq!(&program[error.spans()[0].range()], name);
    }
}
