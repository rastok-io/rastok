//! A keyed lifetime is authored. Birth-state diagnostics never change a transaction.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rastok::compiler::{self, Compilation};
use rastok::connector::contract::ContractCatalog;
use rastok::diagnostics::{Bag, Diagnostic, Phase};
use rastok::plan::GraphVersion;

const JOIN: &str = include_str!("fixtures/instance-birth/join.rkg");
const NOTE: &str = include_str!("fixtures/instance-birth/note.rkg");
const POLICY: &str = "instance = { key = data }\n lifetime = { kind = persistent }";

fn compile(source: &str) -> Result<Compilation, Bag> {
    compiler::compile(&[source], &ContractCatalog::try_m0().unwrap())
}

fn operator(policy: &str, body: &str) -> String {
    format!(
        "val ENABLED = true\ngraph app : App {{ input in: int\n operator gate {{ input in: int\n {policy}\n {body}\n }}\n in -> gate.in\n }}"
    )
}

fn warnings(source: &str) -> Vec<Diagnostic> {
    compile(source)
        .unwrap()
        .warnings
        .into_iter()
        .filter(|w| w.code().as_str() == "W-EMPTY-INSTANCE")
        .collect()
}

#[test]
fn every_state_cell_has_a_value_at_birth() {
    let source = operator("", "var last: int\n on in { last = data }");
    let errors = compile(&source).expect_err("a cell needs an explicit initial value");
    let d = errors
        .diagnostics()
        .iter()
        .find(|d| d.code().as_str() == "E-EXPR")
        .expect("an initializer diagnostic");
    assert!(
        d.message().contains("initial value") && d.message().contains("last"),
        "{d:?}"
    );
    assert!(source[d.spans()[0].range()].starts_with("var last"));
    compile(&source.replace("var last: int", "var last: int? = null")).unwrap();
}

fn has_field(d: &Diagnostic, key: &str, value: &str) -> bool {
    d.fields().iter().any(|(k, v)| *k == key && v == value)
}

#[test]
fn a_missing_var_initializer_suggests_a_declaration_that_compiles() {
    for (ty, value) in [
        ("string", "\"\""),
        ("string?", "null"),
        ("int", "0"),
        ("array<string>", "[]"),
        ("map<string, int>", "{:}"),
        ("Group?", "null"),
    ] {
        let declaration = format!("var last: {ty}");
        let source = format!(
            "type Group = struct {{ name: string }}\n{}",
            operator("", &format!("{declaration}\n on in {{ stop }}"))
        );
        let bag = compile(&source).expect_err("no initial value");
        let d = &bag.diagnostics()[0];
        assert_eq!(d.message(), "`var last` needs an initial value");
        let fix = format!("{declaration} = {value}");
        assert!(
            d.fields()
                .iter()
                .any(|(_, text)| text.contains(&format!("`{fix}`"))),
            "{d:?}"
        );
        compile(&source.replace(&declaration, &fix)).unwrap();
    }
}

fn missing_lifetime(source: &str, owner: &str) {
    let errors = compile(source).expect_err("a keyed owner must state its lifetime");
    let matching: Vec<_> = errors
        .diagnostics()
        .iter()
        .filter(|d| d.code().as_str() == "E-LIFETIME-REQUIRED")
        .collect();
    assert_eq!(matching.len(), 1, "{errors:?}");
    let d = matching[0];
    assert_eq!(d.phase(), Phase::Check);
    assert!(has_field(d, "owner", owner), "{d:?}");
    assert!(has_field(
        d,
        "help",
        "write `lifetime = { kind = persistent }` to keep every instance forever, or choose idle, age, slot or once"
    ));
    assert!(source[d.spans()[0].range()].starts_with("instance"));
}

#[test]
fn every_keyed_owner_names_its_lifetime() {
    missing_lifetime(
        &JOIN.replace("lifetime = { kind = persistent }", ""),
        "decide",
    );
    missing_lifetime(
        "graph accounts : App { input in: int\n instance = { key = data }\n in -> nothing }",
        "accounts",
    );
    missing_lifetime(
        "graph app : App { input in: string\n connector cmd : Process { instance = { key = data }\n command = \"cat\"\n codec = lines\n idempotent = true\n behavior = deterministic }\n in -> cmd\n cmd.out -> nothing\n cmd.err -> nothing\n cmd.exit -> nothing }",
        "cmd",
    );
}

#[test]
fn a_closable_app_owning_an_http_call_is_named_at_its_declaration() {
    let source = r#"graph orders : App {
  input in: string; lifetime = { kind = age; max = duration("1h") }
  connector client : HttpClient { url = "http://example.test"; codec = string
    timeout = duration("1s"); behavior = deterministic }
  in -> client; client.out -> nothing; client.exit -> nothing
}"#;
    let errors = compile(source).expect_err("no closing budgets");
    let d = errors
        .diagnostics()
        .iter()
        .find(|d| d.code().as_str() == "E-INSTANCE")
        .unwrap();
    assert!(
        has_field(d, "name", "orders") && d.message().contains("client"),
        "{d:?}"
    );
    assert!(source[d.spans()[0].range()].contains("orders"));
}

#[test]
fn declaring_the_old_persistent_policy_keeps_its_hash() {
    assert_eq!(
        compile(JOIN).unwrap().hash.to_string(),
        "8ec7e63df87a1aac52fd6e1c10b96bb4663bee788ae9e4e5e8e4bdfea362c5c6"
    );
}

fn scenario(source: &str, expected: Option<(&str, &str)>) {
    let compiled = compile(source).unwrap();
    let warnings: Vec<_> = compiled
        .warnings
        .iter()
        .filter(|w| w.code().as_str() == "W-EMPTY-INSTANCE")
        .collect();
    assert_eq!(
        warnings.len(),
        usize::from(expected.is_some()),
        "{warnings:?}"
    );
    if let Some((owner, trigger)) = expected {
        let w = warnings[0];
        assert!(
            has_field(w, "owner", owner) && has_field(w, "trigger", trigger),
            "{w:?}"
        );
        assert!(has_field(
            w,
            "help",
            "give the instance a delay, or add `stop` if that branch ends its work"
        ));
        assert_eq!(w.phase(), Phase::Check);
    }
    let runs = rastok::lab::run_program(
        &compiled.plan,
        compiled.hash,
        GraphVersion(1),
        &compiled.labs[0],
        None,
    );
    assert_eq!(runs.len(), 1);
    assert!(runs[0].report.passed(), "{:?}", runs[0].report.failures);
}

#[test]
fn a_join_holds_candidates_but_can_retain_nothing_after_it_fires() {
    scenario(JOIN, Some(("decide", "(request, decision)")));
    let stopped = JOIN
        .replace(
            "approved = decision.data.approved }",
            "approved = decision.data.approved }\n      stop",
        )
        .replacen(
            "expect app.ended == nothing",
            "expect app.ended == \"closed\"",
            1,
        );
    scenario(&stopped, None);
}

#[test]
fn the_optional_birth_state_selects_the_absent_case() {
    scenario(NOTE, Some(("dossier", "note")));
    let stopped = NOTE
        .replace(
            "_ => stray = { id = data.id }",
            "_ => { stray = { id = data.id }; stop }",
        )
        .replacen(
            "expect app.ended == nothing",
            "expect app.ended == \"closed\"",
            1,
        );
    scenario(&stopped, None);
}

const IDLE_SESSION: &str = r#"
graph app : App {
  input in: string; output ended: string
  operator session {
    input in: string; output ended: string
    instance = { key = data }
    lifetime = { kind = idle; max = duration("5m") }
    on in { nothing }
    on stop { ended = instance.key }
  }
  in -> session.in; session.ended -> ended
}
lab sessions { scenario closes_after_silence {
  app.in = "account-1"
  advance duration("4m59s")
  expect app.ended == nothing
  advance duration("1s")
  expect app.ended == "account-1"
} }"#;

#[test]
fn a_stateless_session_can_wait_for_silence_to_emit_its_key() {
    scenario(IDLE_SESSION, None);
}

#[test]
fn only_a_persistent_lifetime_warns_with_or_without_an_emitting_stop_handler() {
    for (policy, expected) in [
        ("persistent", 1),
        (r#"idle; max = duration("5m")"#, 0),
        (r#"age; max = duration("5m")"#, 0),
        (r#"slot; max = duration("5m")"#, 0),
        ("once", 0),
    ] {
        let source = IDLE_SESSION.replace(r#"idle; max = duration("5m")"#, policy);
        for stop in ["on stop { ended = instance.key }", ""] {
            let ws = warnings(&source.replace("on stop { ended = instance.key }", stop));
            assert_eq!(ws.len(), expected, "{policy}, {stop}: {ws:?}");
        }
    }
}

#[test]
fn a_close_guard_that_needs_updated_state_does_not_hide_an_empty_birth() {
    let source = NOTE.replace(
        "on stop { ended = \"closed\" }",
        "on stop match { dossier is Open => ended = instance.key\n _ => nothing }",
    );
    scenario(&source, Some(("dossier", "note")));
}

#[test]
fn known_guards_use_only_birth_state_literals_and_unit_constants() {
    let body = "var n: int = 1\n on in match { ENABLED && n == 1 => n = 1\n _ => nothing }";
    assert!(warnings(&operator(POLICY, body)).is_empty());
    assert_eq!(
        warnings(&operator(POLICY, &body.replace("n == 1", "n == 0"))).len(),
        1
    );
}

#[test]
fn message_time_and_instance_values_are_not_birth_constants() {
    for (decl, guard) in [
        ("", "data > 0"),
        ("", "meta.sys.id == \"\""),
        ("", "now() == timestamp(\"2020-01-01T00:00:00Z\")"),
        ("val ready = true", "ready"),
        ("var ready: bool = false", "ready || data > 0"),
        ("", "true || data > 0"),
        ("", "true || now() == timestamp(\"2020-01-01T00:00:00Z\")"),
    ] {
        let body = format!("{decl}\n on in match {{ {guard} => stop\n _ => nothing }}");
        let ws = warnings(&operator(POLICY, &body));
        assert_eq!(ws.len(), 1, "{guard}: {ws:?}");
    }
}

#[test]
fn a_filter_proven_true_at_birth_has_no_rejection_leaf() {
    for predicate in ["true", "ENABLED && n == 1"] {
        let src = operator(
            POLICY,
            &format!("var n: int = 1\n on in where {predicate} {{ stop }}"),
        );
        assert!(warnings(&src).is_empty(), "{predicate}");
    }
    // A true filter only rules out rejection: its accepted body still matters.
    let src = operator(POLICY, "on in where true { nothing }");
    let ws = warnings(&src);
    assert_eq!(ws.len(), 1);
    assert!(src[ws[0].spans()[0].range()].contains("nothing"));
}

#[test]
fn a_consuming_filter_on_the_message_can_reject_at_birth() {
    let src = operator(POLICY, "on in where data > 0 { stop }");
    let ws = warnings(&src);
    assert_eq!(ws.len(), 1);
    assert_eq!(&src[ws[0].spans()[0].range()], "data > 0");
}

#[test]
fn a_start_write_or_stop_exempts_the_owner_but_a_write_at_close_does_not() {
    for clause in ["on start { n = 0 }", "on start { stop }"] {
        assert!(
            warnings(&operator(
                POLICY,
                &format!("var n: int = 0\n on in {{ nothing }}\n {clause}")
            ))
            .is_empty()
        );
    }
    assert_eq!(
        warnings(&operator(
            POLICY,
            "var n: int = 0\n on in { nothing }\n on stop { n = 0 }"
        ))
        .len(),
        1
    );
    for (guard, expected) in [("n == 0", 0), ("n != 0", 1)] {
        let body = format!(
            "var n: int = 0\n on in {{ nothing }}\n on start match {{ {guard} => n = 1\n _ => nothing }}"
        );
        assert_eq!(warnings(&operator(POLICY, &body)).len(), expected);
    }
}

#[test]
fn once_singletons_graphs_and_connectors_do_not_get_birth_warnings() {
    for attr in [
        "",
        "lifetime = { kind = persistent }",
        "instance = { key = data }\n lifetime = { kind = once }",
    ] {
        assert!(warnings(&operator(attr, "on in { nothing }")).is_empty());
    }
    let src = "graph accounts : App { input in: string\n instance = { key = data }\n lifetime = {kind = persistent}\n connector cmd : Process { instance = {key = data}\n lifetime = {kind = persistent}\n command = \"cat\"\n codec = lines\n idempotent = true\n behavior = deterministic }\n in -> cmd\n cmd.out -> nothing\n cmd.err -> nothing\n cmd.exit -> nothing }";
    assert!(warnings(src).is_empty());
}

#[test]
fn only_the_first_reachable_leaf_in_source_order_is_reported() {
    let src = operator(
        POLICY,
        "on in match data > 0 { true => nothing\n false => nothing }",
    );
    let ws = warnings(&src);
    assert_eq!(ws.len(), 1);
    assert!(src[ws[0].spans()[0].range()].starts_with("true =>"));
}

#[test]
fn different_triggers_on_the_same_owner_are_checked_separately() {
    let source = NOTE.replace("on open { dossier = data }", "on open { nothing }");
    let ws = warnings(&source);
    assert_eq!(ws.len(), 2);
    for (warning, trigger) in ws.iter().zip(["open", "note"]) {
        assert!(has_field(warning, "owner", "dossier") && has_field(warning, "trigger", trigger));
    }
}

#[test]
fn an_invalid_sibling_does_not_hide_a_valid_owners_warning() {
    let src = NOTE.replace(
        "operator dossier {",
        "operator invalid { input in: Open\n instance = { key = data.id }\n on in { nothing } }\n  open -> invalid.in\n  operator dossier {",
    );
    let bag = compile(&src).expect_err("the sibling omitted its lifetime");
    for (code, owner) in [
        ("E-LIFETIME-REQUIRED", "invalid"),
        ("W-EMPTY-INSTANCE", "dossier"),
    ] {
        assert!(
            bag.diagnostics()
                .iter()
                .any(|d| d.code().as_str() == code && has_field(d, "owner", owner)),
            "{bag:?}"
        );
    }
}

#[test]
fn a_join_guard_does_not_create_a_consumed_rejection_leaf() {
    for (predicate, expected) in [("false", 0), ("true", 1), ("decision.data.approved", 1)] {
        let source = JOIN.replace(
            "within duration(\"48h\") {",
            &format!("within duration(\"48h\") where {predicate} {{"),
        );
        assert_eq!(warnings(&source).len(), expected, "{predicate}");
    }
}
