//! The selected key belongs to one owner; a lexical value can carry it farther.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use rastok::compiler::compile;
use rastok::connector::contract::ContractCatalog;
use rastok::plan::{GraphVersion, decode, encode};

#[test]
fn local_keys_and_lexical_values_survive_package_transport_and_idle_closure() {
    let source = r#"type Note = struct { user: string, id: int }
graph app : App {
  input in: Note
  output opened: string
  output seen: string
  output closed: string
  graph users {
    input in: Note
    output opened: string
    output seen: string
    output closed: string
    instance = { key = data.user }
    lifetime = { kind = persistent }
    val user = instance.key
    operator notes {
      input in: Note
      output opened: string
      output seen: string
      output closed: string
      instance = { key = { user = data.user; id = data.id } }
      lifetime = { kind = idle; max = duration("2s") }
      val prefix = user + ":"
      val label = prefix + instance.key.user
      on start { opened = instance.key.user }
      on in { seen = label }
      on stop { closed = instance.key.user }
    }
    in -> notes
    notes.opened -> opened
    notes.seen -> seen
    notes.closed -> closed
  }
  in -> users
  users.opened -> opened
  users.seen -> seen
  users.closed -> closed
}
lab owners {
  scenario separate_users {
    app.in = { user = "A"; id = 1 }
    expect app.opened == "A"
    expect app.seen == "A:A"
    app.in = { user = "B"; id = 2 }
    expect app.seen == "B:B"
    advance duration("2s")
    expect app.closed == "A"
    expect app.closed == "B"
  }
}"#;
    let built = compile(&[source], &ContractCatalog::try_m0().unwrap()).unwrap();
    let (plan, hash) = decode(&encode(&built.plan, &built.hash)).unwrap();
    let runs = rastok::lab::run_program(&plan, hash, GraphVersion(1), &built.labs[0], None);
    assert_eq!(runs.len(), 1);
    assert!(runs[0].report.passed(), "{:?}", runs[0].report);
}

#[test]
fn a_connector_closes_its_own_keyed_arguments_at_instance_birth() {
    let program = r#"graph app : App {
  input in: string
  output out: string
  connector child : Process {
    instance = { key = data }
    lifetime = { kind = once }
    closing = { drain_for = duration("1s"); settle_for = duration("1s") }
    mode = job
    command = "cat"
    val folder = "/work/" + instance.key
    args = [folder]
    codec = lines
    timeout = duration("3s")
    behavior = deterministic
  }
  in -> child -> out
  child.err -> nothing
  child.exit -> nothing
}
lab keys {
  mock child { on in { out = .; exit = Exited { exit_code = 0; signal = null } } }
  scenario local_args {
    app.in = "A"
    expect app.out == "A"
  }
}"#;
    let built = compile(&[program], &ContractCatalog::try_m0().unwrap()).unwrap();
    let (plan, hash) = decode(&encode(&built.plan, &built.hash)).unwrap();
    let owner = &plan.nodes[1];
    let rastok::plan::NodeKind::Connector(spec) = &owner.body else {
        unreachable!()
    };
    assert!(matches!(
        spec.attribute("args"),
        Some(rastok::plan::AttrSetting::Expr {
            site: rastok::plan::EvaluationSite::Instance,
            ..
        })
    ));
    let runs = rastok::lab::run_program(&plan, hash, GraphVersion(1), &built.labs[0], None);
    assert_eq!(runs.len(), 1);
    assert!(runs[0].report.passed(), "{:?}", runs[0].report);
    assert!(runs[0].records.iter().any(|r| matches!(r,
        rastok::journal::Record::Egress(rastok::journal::EgressRecord::Call(call))
            if call.intent.resolved_settings.get("args") == Some(&rastok::value::Value::Array(vec![rastok::value::Value::String("/work/A".into())])))));
    // A plan-constant Retry policy does not make unrelated owner values constant.
    let retried = program.replace(
        "child : Process {",
        "child : Process + Retry {
    idempotent = true
    Retry.attempts = 2
    Retry.on = [TimeoutExpired]
    Retry.delay = { kind = fixed; after = duration(\"1s\") }",
    );
    let built = compile(&[&retried], &ContractCatalog::try_m0().unwrap()).unwrap();
    let (plan, _) = decode(&encode(&built.plan, &built.hash)).unwrap();
    assert!(plan.nodes[1].retry_spec().is_some());
}

#[test]
fn a_route_inferred_composite_key_can_be_read_at_its_resolved_type() {
    let program = r#"graph app : App {
  input in: struct { name: string }
  output out: string
  operator read {
    instance = { key = { record = data } }
    lifetime = { kind = once }
    on in { out = instance.key.record.name }
  }
  in -> read -> out
}
lab keys { scenario carried {
  app.in = { name = "A" }
  expect app.out == "A"
} }"#;
    let built = compile(&[program], &ContractCatalog::try_m0().unwrap()).unwrap();
    let (plan, hash) = decode(&encode(&built.plan, &built.hash)).unwrap();
    let runs = rastok::lab::run_program(&plan, hash, GraphVersion(1), &built.labs[0], None);
    assert!(runs[0].report.passed(), "{:?}", runs[0].report);
}

#[test]
fn a_key_cannot_be_assigned_inherited_or_used_to_select_itself() {
    let catalog = ContractCatalog::try_m0().unwrap();
    for (body, root, detail) in [
        ("on in { out = instance.key }", "", "needs an owner"),
        (
            "on in { out = instance.key }",
            "instance = { key = data }; lifetime = { kind = persistent }",
            "needs an owner",
        ),
        (
            "instance = { key = instance.key }; lifetime = { kind = once }; on in { out = . }",
            "",
            "cannot read itself",
        ),
        (
            "instance = { key = data }; lifetime = { kind = once }; on in { instance.key = \"B\"; out = . }",
            "",
            "read-only",
        ),
    ] {
        let source = format!(
            "graph app : App {{ input in: string; output out: string; {root}\n operator op {{ input in: string; output out: string; {body} }}\n in -> op -> out }}"
        );
        let err = compile(&[&source], &catalog).expect_err("invalid contextual key");
        assert!(
            err.diagnostics()
                .iter()
                .any(|d| d.code().as_str() == "E-EXPR" && d.message().contains(detail)),
            "{err:?}"
        );
    }
}
