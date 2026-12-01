//! A refusal identifies what the author can change at the authored position.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use rastok::{compiler::compile, connector::contract::ContractCatalog, diagnostics::Diagnostic};

fn refusal(source: &str, code: &str) -> Diagnostic {
    let bag = compile(&[source], &ContractCatalog::try_m0().unwrap()).expect_err("invalid source");
    bag.diagnostics()
        .iter()
        .find(|d| d.code().as_str() == code)
        .unwrap()
        .clone()
}

#[test]
fn a_struct_assignment_names_the_mistyped_or_missing_field() {
    let source = r#"type Config = struct { name: string, slots: uint }
graph app : App { input in: Config; in -> nothing }
val small = { name = "a"; slots = 3 }
lab L { scenario check { app.in = small } }"#;
    let d = refusal(source, "E-PORT-TYPE");
    for word in ["Config", "slots", "int", "uint"] {
        assert!(d.message().contains(word), "{}", d.message());
    }
    for (value, detail) in [
        ("{ name = \"a\" }", "slots: uint"),
        ("{ name = \"a\"; slots = 1u; extra = 2 }", "extra"),
    ] {
        let d = refusal(
            &source.replace("app.in = small", &format!("app.in = {value}")),
            "E-PORT-TYPE",
        );
        assert!(d.message().contains(detail), "{}", d.message());
        let printed = rastok::render::render(&d, &rastok::render::Sources::new());
        assert!(
            !printed
                .lines()
                .any(|line| matches!(line.trim(), "= expected: struct" | "= found: struct")),
            "{printed}"
        );
    }
}

#[test]
fn long_metadata_is_a_scalar_outside_the_metadata_integer_domain() {
    let d = refusal(
        r#"graph app : App { input in: long; output out: long
 operator tag { input in: long; output out: long; on in { out = { data = data; meta.app.n = data } } }
 in -> tag -> out }"#,
        "E-META-ZONE",
    );
    for word in ["long", "int", "scalar"] {
        assert!(d.message().contains(word), "{}", d.message());
    }
    assert!(!d.message().contains("composites"));
}

#[test]
fn a_loop_control_refusal_locates_the_descendants_finite_lifetime() {
    let source = r#"graph app : App { input in: int; output out: int
 graph steps : Loop { input in: int; output out: int; output err: union { LoopExpired { last_state: int } }
   Loop.fuel = 5
   operator turn { input in: int; output next: int; output done: int; output side: int
     on in match { data < 3 => { side = data; next = data + 1 }; _ => done = data } }
   operator item { input in: int; instance = { key = data }
     lifetime = { kind = idle; max = duration("1h") }; on in { stop } }
   in -> turn; turn.next -> Loop.next; turn.done -> out; turn.side -> item
 }
 in -> steps; steps.out -> out; steps.err -> nothing }"#;
    let d = refusal(source, "E-LOOP-CONTROL");
    assert!(
        d.message().contains("steps.item") && d.message().contains("lifetime"),
        "{}",
        d.message()
    );
    assert!(source[d.spans()[0].range()].starts_with("lifetime"));
}
