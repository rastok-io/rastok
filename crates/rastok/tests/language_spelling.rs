//! Public spellings: source names may change without renumbering a plan.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rastok::compiler::compile;
use rastok::connector::contract::ContractCatalog;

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
