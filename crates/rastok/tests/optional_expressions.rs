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
fn string_member_functions_compare_strings_in_a_decoded_package() {
    assert_roundtrip_scenarios(include_str!("fixtures/language_0_2/string-search.rkg"), 2);
}

#[test]
fn integer_literals_take_the_declared_type_without_changing_the_suffixed_plan() {
    let source = include_str!("fixtures/language_0_2/integer-destinations.rkg");
    let compilation = compile(&[source], &ContractCatalog::try_m0().unwrap()).unwrap();
    // Measured on the same program with explicit unsigned literals.
    assert_eq!(
        compilation.hash.to_string(),
        "22a15fa20702d2128c6110108cd1fafb51166c31fd22e511c5ce172d6002de13"
    );
    assert_roundtrip_scenarios(source, 1);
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
        (
            "uint",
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
