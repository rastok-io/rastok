//! Optional JSON members are inspected by the pure expression consumer.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rastok::{compiler::compile, connector::contract::ContractCatalog, expr, plan};

#[test]
fn collection_membership_survives_package_validation() {
    let p = compile(
        &[include_str!(
            "fixtures/language_0_2/collection-membership.rkg"
        )],
        &ContractCatalog::try_m0().unwrap(),
    )
    .unwrap();
    let (decoded, hash) = plan::decode(&plan::encode(&p.plan, &p.hash)).unwrap();
    assert_eq!(hash, p.hash);
    let runs = rastok::lab::run(&decoded, plan::GraphVersion(1), &p.labs[0]);
    assert_eq!(runs.len(), 2);
    for run in runs {
        assert!(run.report.passed(), "{:?}", run.report.failures);
    }
}

#[test]
fn membership_checks_literals_against_the_declared_element_or_key() {
    let src = r#"type Set = struct { keys: map<string(3), long>, items: array<string(3)> }
graph app : App { input in: Set; output out: bool
  operator inspect { input in: Set; output out: bool
    on in { out = "été" in data.keys && "été" in data.items }
  }
  in -> inspect -> out
}
lab L { scenario present { app.in = { keys = {"été": 1}; items = ["été"] }
    expect app.out == true } }"#;
    let catalog = ContractCatalog::try_m0().unwrap();
    let compilation = compile(&[src], &catalog).unwrap();
    let (decoded, _) = plan::decode(&plan::encode(&compilation.plan, &compilation.hash)).unwrap();
    assert!(
        rastok::lab::run(&decoded, plan::GraphVersion(1), &compilation.labs[0])[0]
            .report
            .passed()
    );
    for port in ["keys", "items"] {
        let longer = src.replace(
            &format!("\"été\" in data.{port}"),
            &format!("\"longer\" in data.{port}"),
        );
        let errors = compile(&[&longer], &catalog).unwrap_err();
        assert!(
            errors
                .diagnostics()
                .iter()
                .any(|d| d.message().contains("exceeds 3 characters")),
            "{errors:?}"
        );
    }
}

#[test]
fn an_optional_struct_cast_reads_nested_members_by_value_for_maps_and_structs() {
    let source = r#"type Result = struct { inner: struct { n: long } }
graph app : App { input in: variant; output out: bool
 operator read { input in: variant; output out: bool
   on in { out = (data as? Result) is Result } }
 in -> read -> out
}
lab app { scenario read {
 app.in = { inner = { n = 1u } }
 expect app.out == true
 app.in = json! {"inner":{"n":1}}
 expect app.out == true
 app.in = { inner = { n = 18446744073709551615u } }
 expect app.out == false
} }"#;
    let p = compile(&[source], &ContractCatalog::try_m0().unwrap()).unwrap();
    let r = rastok::lab::run(&p.plan, plan::GraphVersion(1), &p.labs[0]);
    assert!(r[0].report.passed(), "{:?}", r[0].report.failures);
}

#[test]
fn a_tested_struct_field_keeps_its_type_in_a_record_emission() {
    let source = r#"type Line = struct { id: string }
type Out = struct { id: string }
graph app : App { input in: variant; output out: Out
 operator read { input in: variant; output out: Out
   on in match { data is Line => out = { id = data.id }; _ => nothing } }
 in -> read -> out
}
lab app { scenario read {
 app.in = { id = "ok" }
 expect app.out == { id = "ok" }
 app.in = "not a record"
 expect app.out == nothing
} }"#;
    let p = compile(&[source], &ContractCatalog::try_m0().unwrap()).unwrap();
    let (decoded, _) = plan::decode(&plan::encode(&p.plan, &p.hash)).unwrap();
    let r = rastok::lab::run(&decoded, plan::GraphVersion(1), &p.labs[0]);
    assert!(r[0].report.passed(), "{:?}", r[0].report.failures);
}

const SOURCE: &str = r#"
graph presence : App {
  input in: map<string, variant>
  output out: bool
  operator inspect {
    input in: map<string, variant>
    output out: bool
    on in { out = has(data.usage) }
  }
  in -> inspect -> out
}
lab presence {
  simulation objects {
    scenario absent {
      app.in = { "other": 1 }
      expect app.out where data == false
    }
    scenario null_is_present {
      app.in = { "usage": null }
      expect app.out where data == true
    }
    scenario zero_is_present {
      app.in = { "usage": 0 }
      expect app.out where data == true
    }
  }
}
"#;

#[test]
fn a_pinned_route_names_the_destination_alias_even_when_another_type_has_its_fields() {
    let source = r#"type Line = struct { id: string }
type Out = struct { id: string }
type Before = struct { id: int }
graph app : App { input in: Before; output out: Out; in -> out }"#;
    let bag = compile(&[source], &ContractCatalog::try_m0().unwrap()).unwrap_err();
    let d = &bag.diagnostics()[0];
    assert_eq!(d.code().as_str(), "E-PORT-TYPE");
    assert!(
        d.message().contains("to `Out`") && d.message().contains("field `id`"),
        "{}",
        d.message()
    );
}

#[test]
fn presence_survives_package_validation_and_execution() {
    let compiled = compile(&[SOURCE], &ContractCatalog::try_m0().unwrap()).unwrap();
    let bytes = plan::encode(&compiled.plan, &compiled.hash);
    let (decoded, hash) = plan::decode(&bytes).unwrap();
    assert_eq!(decoded, compiled.plan);
    assert_eq!(hash, compiled.hash);
    assert_eq!(plan::encode(&decoded, &hash), bytes);
    let runs = rastok::lab::run(&decoded, plan::GraphVersion(1), &compiled.labs[0]);
    assert_eq!(runs.len(), 3);
    assert!(runs.iter().all(|run| run.report.passed()), "{runs:?}");
}

#[test]
fn pure_constants_do_not_read_the_missing_final_member() {
    let source = SOURCE
        .replace("graph presence", "val options = { \"model\": \"fixture\" }\nval configured = has(options.usage)\ngraph presence")
        .replace("out = has(data.usage)", "out = configured")
        .replace("data == true", "data == false");
    let compiled = compile(&[&source], &ContractCatalog::try_m0().unwrap()).unwrap();
    let runs = rastok::lab::run(&compiled.plan, plan::GraphVersion(1), &compiled.labs[0]);
    assert!(runs.iter().all(|run| run.report.passed()), "{runs:?}");
}

#[test]
fn a_forged_presence_call_cannot_hide_its_receiver_or_key_type() {
    let compiled = compile(&[SOURCE], &ContractCatalog::try_m0().unwrap()).unwrap();
    for args in [
        vec![],
        vec![expr::Expr::Path(vec!["data".into()])],
        vec![
            expr::Expr::Path(vec!["data".into()]),
            expr::Expr::Path(vec!["data".into()]),
        ],
        vec![
            expr::Expr::Literal(rastok::envelope::Value::Int(7)),
            expr::Expr::Literal(rastok::envelope::Value::String("usage".into())),
        ],
    ] {
        let mut raw = compiled.plan.clone().into_inner();
        let plan::NodeKind::Operator(operator) = &mut raw.nodes[1].body else {
            panic!("one Operator")
        };
        let handlers = &mut operator.handlers;
        let plan::Dispatch::Linear(steps) = &mut handlers[0].dispatch else {
            panic!("one linear handler")
        };
        let plan::DispatchStep::Emit {
            value: plan::EmitValue::Data(value),
            ..
        } = &mut steps[0]
        else {
            panic!("one value emission")
        };
        // Keep the serialized result claim Bool. Independent checking must
        // derive validity from the operands, not from that claim.
        value.root = expr::Expr::Call {
            function: expr::Function::Has,
            args,
        };
        assert!(plan::ValidatedExecutionPlan::try_from(raw).is_err());
    }
}

#[test]
fn presence_and_presence_control_flow_preserve_receiver_classification() {
    for body in [
        "out = has(data.usage)",
        "match { has(data.usage) => out = true; _ => out = false }",
    ] {
        let source = SOURCE
            .replace(
                "input in: map<string, variant>",
                "input in: map<string, variant> @sensitive(level = Restricted)",
            )
            .replace("out = has(data.usage)", body);
        let compiled = compile(&[&source], &ContractCatalog::try_m0().unwrap()).unwrap();
        let (decoded, _) = plan::decode(&plan::encode(&compiled.plan, &compiled.hash)).unwrap();
        let output = decoded
            .resolved_ports()
            .boundary()
            .iter()
            .find(|port| port.port().name() == "out")
            .unwrap();
        assert!(
            !output.annotations().is_empty(),
            "presence cannot declassify the receiver"
        );
    }
}
