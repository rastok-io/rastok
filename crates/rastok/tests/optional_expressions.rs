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
