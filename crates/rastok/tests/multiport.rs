//! Multiport execution — the first M1 lift: envelopes enter through
//! DECLARED boundary inputs and fan out through named node ports and
//! named boundary outputs, end to end in the Lab. The refusals stay
//! typed: a wrong-direction injection, an unknown input, a source-
//! connector injection (still deferred), and the machine's own
//! verified ingress. The INGRESS record carries its port as key 12,
//! omitted for the default `in` (identity.md §3, D-2026-08-08-2).

#![allow(clippy::disallowed_types, clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rastok::compiler::compile;
use rastok::connector::contract::ContractCatalog;

fn check_handler_route(
    body: &str,
    target: &str,
) -> Result<rastok::compiler::Compilation, rastok::diagnostics::Bag> {
    let source = format!(
        "graph app : App {{ input in: string; operator receiver {{ {body} }} in -> {target}; receiver.out -> nothing }}"
    );
    compile(&[&source], &ContractCatalog::try_m0().unwrap())
}

#[test]
fn a_bare_route_does_not_select_the_only_named_input() {
    let error = check_handler_route("input event: string; on event { out = data }", "receiver")
        .unwrap_err();
    let diagnostic = error
        .diagnostics()
        .iter()
        .find(|d| d.code().as_str() == "E-HANDLER-MISSING")
        .unwrap();
    assert!(diagnostic.message().contains("route to `receiver.event`"));
    assert!(
        diagnostic
            .fields()
            .contains(&("node", "receiver".to_owned()))
    );
    assert!(diagnostic.fields().contains(&("port", "in".to_owned())));
    assert_eq!(diagnostic.spans().len(), 1);
}

#[test]
fn a_bare_route_with_several_handled_inputs_lists_them_without_choosing() {
    let error = check_handler_route(
        "input first: string; input second: string; on first { out = data } on second { out = data }",
        "receiver",
    )
    .unwrap_err();
    let diagnostic = error
        .diagnostics()
        .iter()
        .find(|d| d.code().as_str() == "E-HANDLER-MISSING")
        .unwrap();
    assert!(diagnostic.message().contains("first"));
    assert!(diagnostic.message().contains("second"));
    assert!(!diagnostic.message().contains("route to"));
}

#[test]
fn a_declared_input_requires_a_handler_when_wired() {
    let error = check_handler_route(
        "input in: string; input event: string; on event { out = data }",
        "receiver.in",
    )
    .unwrap_err();
    let diagnostic = error
        .diagnostics()
        .iter()
        .find(|d| d.code().as_str() == "E-HANDLER-MISSING")
        .unwrap();
    assert!(diagnostic.message().contains("no handler for `in`"));
    assert!(diagnostic.message().contains("event"));
    assert!(!diagnostic.message().contains("route to"));
}

#[test]
fn an_explicit_route_selects_a_named_handler() {
    check_handler_route(
        "input event: string; on event { out = data }",
        "receiver.event",
    )
    .unwrap();
}

#[test]
fn a_join_is_a_handler_for_each_input_it_consumes() {
    let source = r#"graph app : App {
      input in: string
      operator pair {
        input left: string
        input right: string
        on (left, right) { out = left.data }
      }
      in -> { pair.left pair.right }
      pair.out -> nothing
    }"#;
    compile(&[source], &ContractCatalog::try_m0().unwrap()).unwrap();
}

#[test]
fn a_rejected_handler_does_not_also_count_as_a_missing_handler() {
    let error = check_handler_route("on in where data > { nothing }", "receiver").unwrap_err();
    assert_eq!(error.diagnostics().len(), 1, "{error:?}");
    assert_eq!(error.diagnostics()[0].code().as_str(), "E-EXPR");
}

/// One input fanning to two named outputs through named node ports.
const SORTER: &str = r#"
graph sorter : App {
  input in: variant
  output high: variant
  output low: variant
  operator route {
    on in {
      hot = data
      cold = data
    }
  }

  in -> route
  route.hot -> high
  route.cold -> low
}

lab sorter {
  simulation probing {
    scenario split {
      app.in = {v = 1}
      expect app.high
      expect app.low
    }
  }
}
"#;

/// Two declared inputs, each reaching its own handler.
const MERGER: &str = r#"
graph merge : App {
  input alpha: variant
  input beta: variant
  output out: variant

  operator join {
    var seen : int = 0
    on a {
      seen = seen + 1
      out = data
    }
    on b {
      seen = seen + 1
      out = data
    }
  }

  alpha -> join.a
  beta -> join.b
  join -> out
}

lab merge {
  simulation probing {
    scenario both {
      app.alpha = {v = 1}
      expect app.out
      app.beta = {v = 2}
      expect app.out
    }
  }
}
"#;

/// The world's half of an Avro ingress: the transport's content
/// type rides `meta.ext` (D-2026-08-10-4).
fn opaque_ext() -> rastok::envelope::Namespace {
    let mut ext = rastok::envelope::Namespace::new();
    ext.insert(
        String::from("content_type"),
        rastok::envelope::MetaValue::Scalar(rastok::envelope::Scalar::String(String::from(
            "application/vnd.apache.arrow.stream",
        ))),
    );
    ext
}

fn lab_passes(source: &str) {
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid unit");
    let runs = rastok::lab::run(
        &compilation.plan,
        rastok::plan::GraphVersion(1),
        &compilation.labs[0],
    );
    for run in &runs {
        assert!(run.report.passed(), "{:#?}", run.report.failures);
    }
    assert!(!runs.is_empty(), "the lab ran its scenarios");
}

#[test]
fn named_outputs_fan_out() {
    lab_passes(SORTER);
}

#[test]
fn named_inputs_reach_their_handlers() {
    lab_passes(MERGER);
}

fn refusal_code(graph: &str, injection: &str) -> Vec<&'static str> {
    let source = format!(
        "{graph}\nlab merge {{\n  simulation probing {{\n    scenario s {{\n      \
         {injection} = {{v = 1}}\n      expect app.out\n    }}\n  }}\n}}\n"
    );
    let bag = compile(
        &[source.as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("the scenario refuses");
    bag.diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.code().as_str())
        .collect()
}

const MERGER_GRAPH: &str = r#"
graph merge : App {
  input alpha: variant
  output out: variant

  operator join {
    on a {
      out = data
    }
  }

  alpha -> join.a
  join -> out
}
"#;

#[test]
fn an_injection_at_an_output_refuses_by_direction() {
    // Conventional `out`, and a graph output generally, is not an
    // ingress — the world cannot write the graph's own answers.
    assert!(
        refusal_code(MERGER_GRAPH, "app.out").contains(&"E-PORT-DIRECTION"),
        "{:?}",
        refusal_code(MERGER_GRAPH, "app.out")
    );
}

#[test]
fn an_injection_at_an_unknown_input_refuses_by_name() {
    assert!(
        refusal_code(MERGER_GRAPH, "app.ghost").contains(&"E-PORT-UNKNOWN"),
        "{:?}",
        refusal_code(MERGER_GRAPH, "app.ghost")
    );
}

#[test]
fn a_source_connector_injection_stays_deferred() {
    // Injection at a node keeps refusing BY NAME — it joins with the
    // source Drivers, not with this lift.
    assert!(
        refusal_code(MERGER_GRAPH, "join.a").contains(&"E-CHECK-DEFERRED"),
        "{:?}",
        refusal_code(MERGER_GRAPH, "join.a")
    );
}

#[test]
fn the_machine_verifies_the_ingress_port() {
    // The raw API is verified, not trusted: a submission at a port
    // that is not a graph input refuses typed, before any journal
    // append.
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Namespace, Value};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::{Execution, ExecutionFault};

    let compilation = compile(
        &[MERGER_GRAPH],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
    let submission = |port: &str| IngressProposal {
        provenance: IngressProvenance::single(rastok::node::Path::new(["probe"]).unwrap()),
        draft: EnvelopeDraft {
            port: rastok::node::Port::new(port).unwrap(),
            data: Data::materialized(Value::String(String::from("go"))),
            ext: Namespace::new(),
        },
        sequence: IngressSequence::Next,
        session: None,
    };
    assert!(matches!(
        execution.accept_input(&mut journal, submission("out")).unwrap_err(),
        ExecutionFault::UnknownIngress(port) if port.name() == "out"
    ));
    assert!(matches!(
        execution.accept_input(&mut journal, submission("ghost")).unwrap_err(),
        ExecutionFault::UnknownIngress(port) if port.name() == "ghost"
    ));
    // The declared input accepts.
    execution
        .accept_input(&mut journal, submission("alpha"))
        .expect("a declared input ingresses");
}

#[test]
fn the_inbound_record_carries_its_port_and_omits_the_default() {
    use rastok::canonical_cbor::{Value as Cbor, decode};
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Encoding, Namespace};
    use rastok::journal::{Journal, MemJournal};
    use rastok::plan::GraphVersion;

    let mut journal = MemJournal::new(GraphVersion(1));
    let submission = |port: &str| IngressProposal {
        provenance: IngressProvenance::single(rastok::node::Path::new(["probe"]).unwrap()),
        draft: EnvelopeDraft {
            port: rastok::node::Port::new(port).unwrap(),
            data: Data::encoded(Encoding::Raw, *b"go"),
            ext: Namespace::new(),
        },
        sequence: IngressSequence::Next,
        session: None,
    };
    journal.append_ingress(submission("in")).unwrap();
    journal.append_ingress(submission("alpha")).unwrap();
    let trace = rastok::golden::project(journal.records());
    let input_port = |index: usize| {
        let bytes = trace.record_bytes(index).expect("a projected record");
        let (tree, _) = decode(bytes).expect("canonical bytes");
        let Cbor::Map(pairs) = tree else {
            panic!("a record map");
        };
        pairs.get(&12).cloned()
    };
    assert_eq!(input_port(0), None, "the default `in` is omitted");
    assert_eq!(
        input_port(1),
        Some(Cbor::Text(String::from("alpha"))),
        "a named ingress is sealed as key 12"
    );
}

// ===== typed ports — the annotation is a public contract =====

/// A pinned input types the handler's `data`; the emission is `int`
/// through `size`, satisfying the pinned output — and the whole
/// contract rides the Lab.
const TYPED: &str = r#"
graph typed : App {
  input feed : string

  operator gauge {
    input evt : string
    output score : int

    on evt {
      score = size(data)
    }
  }

  feed -> gauge.evt
  gauge.score -> out
}

lab typed {
  simulation probing {
    scenario measures {
      app.feed = "salut"
      expect app.out where data == 5
    }
  }
}
"#;

#[test]
fn a_typed_graph_rides_the_lab() {
    lab_passes(TYPED);
}

#[test]
fn a_pinned_input_types_the_handler_data() {
    // `data` is a string in this handler — multiplying it must refuse at
    // check; with the old `dyn`, this compiled and faulted at run.
    let source = "graph g : App {\n  operator o {\n    input evt : string\n    on evt { out = data * 2 }\n  }\n  in -> o.evt\n  o -> out\n}\n";
    let bag = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("string times int refuses");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().as_str() == "E-EXPR"),
        "{bag:?}"
    );
}

#[test]
fn an_emission_against_a_pinned_output_refuses() {
    let source = "graph g : App {\n  operator o {\n    output score : int\n    on in { score = \"nope\" }\n  }\n  in -> o\n  o.score -> out\n}\n";
    let bag = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("a string emission into an int port");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().as_str() == "E-PORT-TYPE"),
        "{bag:?}"
    );
}

#[test]
fn mismatched_pinned_edge_ends_refuse() {
    let source = "graph g : App {\n  operator a {\n    output score : int\n    on in { score = 1 }\n  }\n  operator b {\n    input evt : string\n    on evt { out = data }\n  }\n  in -> a\n  a.score -> b.evt\n  b -> out\n}\n";
    let bag = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("int wired into string");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().as_str() == "E-PORT-TYPE"),
        "{bag:?}"
    );
}

#[test]
fn a_typed_injection_refuses_by_contract() {
    let source = "graph g : App {\n  input alpha : int\n\n  operator o {\n    on a { out = data }\n  }\n  alpha -> o.a\n  o -> out\n}\n\nlab g {\n  simulation probing {\n    scenario s {\n      app.alpha = \"text\"\n      expect app.out\n    }\n  }\n}\n";
    let bag = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("a string injection into an int input");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().as_str() == "E-PORT-TYPE"),
        "{bag:?}"
    );
}

#[test]
fn typed_ports_travel_in_the_package() {
    use rastok::plan;
    let compilation = compile(
        &[TYPED],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let gauge = compilation
        .plan
        .plan()
        .nodes
        .iter()
        .find(|node| node.path.to_string() == "gauge")
        .expect("the operator");
    assert!(
        gauge
            .ports
            .iter()
            .any(|decl| decl.port.name() == "evt"
                && decl.ty == Some(rastok::datatype::DataType::String)),
        "the pinned input travels: {:?}",
        gauge.ports
    );
    assert!(
        compilation
            .plan
            .plan()
            .boundary()
            .iter()
            .any(|decl| decl.port.name() == "feed"
                && decl.ty == Some(rastok::datatype::DataType::String)),
        "the pinned boundary input travels: {:?}",
        compilation.plan.plan().boundary()
    );
    let bytes = plan::encode(&compilation.plan, &compilation.hash);
    let (decoded, declared) = plan::decode(&bytes).expect("the typed package opens");
    assert_eq!(decoded, compilation.plan, "types included");
    assert_eq!(declared, compilation.hash);
}

#[test]
fn the_annotation_is_identity() {
    // Pinning a type is a public contract — two graphs differing only
    // by the annotation are two identities.
    let annotated = "graph g : App {\n  input in: string\n  output out: string\n  operator o {\n    input evt : string\n    on evt { out = data }\n  }\n  in -> o.evt\n  o -> out\n}\n";
    let bare = annotated.replace(" : string", "");
    let one = compile(
        &[annotated],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let two = compile(
        &[bare.as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    assert_ne!(one.hash, two.hash, "the annotation is identity material");
    assert_ne!(one.plan, two.plan);
}

// ===== observation direction — no false green at the boundary =====

fn expect_refusal(expectation: &str) -> Vec<&'static str> {
    let source = format!(
        "{MERGER_GRAPH}\nlab merge {{\n  simulation probing {{\n    scenario s {{\n      \
         app.alpha = {{v = 1}}\n      {expectation}\n    }}\n  }}\n}}\n"
    );
    let bag = compile(
        &[source.as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("the expectation refuses");
    bag.diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.code().as_str())
        .collect()
}

#[test]
fn an_expectation_on_an_input_refuses_by_direction() {
    // The reviewer's false green: the machine logs nothing at an
    // ingress, so `expect 0` there was vacuously true. An input as
    // an observation target now refuses like any wrong direction.
    assert!(
        expect_refusal("expect 0 app.alpha").contains(&"E-PORT-DIRECTION"),
        "{:?}",
        expect_refusal("expect 0 app.alpha")
    );
    assert!(
        expect_refusal("expect 0 app.in").contains(&"E-PORT-DIRECTION"),
        "{:?}",
        expect_refusal("expect 0 app.in")
    );
}

// ===== the conformance matrix — one notion, every EmitValue form =====

fn gauge_graph(body: &str) -> String {
    format!(
        "graph g : App {{\n  operator o {{\n    input evt : string\n    output score : int\n\n    \
         on evt {{\n      {body}\n    }}\n  }}\n\n  in -> o.evt\n  o.score -> out\n}}\n"
    )
}

fn conformance_refuses(body: &str) {
    let source = gauge_graph(body);
    let bag = compile(
        &[source.as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("the pin holds");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().as_str() == "E-PORT-TYPE"),
        "`{body}` must breach: {bag:?}"
    );
}

#[test]
fn every_emit_form_answers_to_the_pin() {
    // The reviewer's counter-examples, one per form. Identity: the
    // string input crosses an int output unchanged.
    conformance_refuses("score = .");
    // Record: a struct construction into a scalar pin.
    conformance_refuses("score = {v = 1}");
    // Patch, field write: builds structure, no scalar pin holds it.
    conformance_refuses("score = {data.x = 1}");
    // Patch, whole-data write: answers with the written type.
    conformance_refuses("score = {data = \"nope\"}");
    // Data: the 32-bit bound of `int`, on a constant — the exact
    // var-initializer rule.
    conformance_refuses("score = 2147483648");
}

#[test]
fn conforming_forms_pass() {
    // Data with the right type and range.
    compile(
        &[gauge_graph("score = size(data)").as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("int through the int pin");
    // Patch, whole-data write of the pinned type.
    compile(
        &[gauge_graph("score = {data = 7}").as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a whole-data write of the pinned type");
    // Nothing produces nothing.
    compile(
        &[gauge_graph("score = nothing").as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("nothing conforms");
    // Identity through matching pins.
    let echoed = "graph g : App {\n  operator o {\n    input evt : string\n    output echo : string\n\n    on evt {\n      echo = .\n    }\n  }\n\n  in -> o.evt\n  o.echo -> out\n}\n";
    compile(
        &[echoed],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("string through the string pin, unchanged");
}

#[test]
fn a_typed_injection_matrix_holds_at_the_boundary() {
    let inject = |value: &str| {
        format!(
            "graph g : App {{\n  input alpha : int\n\n  operator o {{\n    on a {{ out = data }}\n  }}\n  alpha -> o.a\n  o -> out\n}}\n\nlab g {{\n  simulation probing {{\n    scenario s {{\n      app.alpha = {value}\n      expect app.out\n    }}\n  }}\n}}\n"
        )
    };
    // The reviewer's map through the int input.
    let bag = compile(
        &[inject("{v = 1}").as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("a map breaches");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().as_str() == "E-PORT-TYPE"),
        "{bag:?}"
    );
    // The bound, at ingress.
    let bag = compile(
        &[inject("2147483648").as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("the bound holds");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().as_str() == "E-PORT-TYPE"),
        "{bag:?}"
    );
    // A conforming constant passes.
    compile(
        &[inject("7").as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("an int through the int input");
}

// ===== the resolved contract table travels in the plan =====

#[test]
fn a_resolved_contract_port_table_enters_the_validated_plan_complete() {
    use rastok::connector::contract::{
        AttributeSpec, ConnectorContract, EvaluationSite, PortContract, PortDataType, PortTypeRule,
        Presence, ValueDomain,
    };
    use rastok::node::PortDirection;

    // B5 closes the old hole: a contract name and direction are not enough
    // to make a usable port. The resolved sheet ships every row with its
    // effective type; no named port becomes an implicit variant. Extra inputs
    // can travel unused; every producible output below is disposed explicitly.
    const PROBE_SHEET: ConnectorContract = ConnectorContract {
        id: "org.rastok.test/probe@1",
        name: "Probe",
        roles: rastok::connector::ConnectorDirection::Outbound,
        exchange: rastok::connector::ExchangeKind::Call,
        ports: &[
            PortContract {
                name: "in",
                direction: PortDirection::Input,

                ty: PortTypeRule::Fixed(PortDataType::Variant),
            },
            PortContract {
                name: "request",
                direction: PortDirection::Input,

                ty: PortTypeRule::Fixed(PortDataType::Variant),
            },
            PortContract {
                name: "out",
                direction: PortDirection::Output,

                ty: PortTypeRule::Fixed(PortDataType::Variant),
            },
            PortContract {
                name: "err",
                direction: PortDirection::Output,

                ty: PortTypeRule::Fixed(PortDataType::Variant),
            },
            PortContract {
                name: "response",
                direction: PortDirection::Input,

                ty: PortTypeRule::Fixed(PortDataType::Variant),
            },
            PortContract {
                name: "exit",
                direction: PortDirection::Output,

                ty: PortTypeRule::Fixed(PortDataType::Variant),
            },
        ],
        common: &[AttributeSpec {
            name: "behavior",
            presence: Presence::Required,
            domain: ValueDomain::Choice(&["deterministic"]),
            latest_site: EvaluationSite::Plan,
        }],
        selector: None,
    };
    let registry = ContractCatalog::try_m0()
        .expect("the standard catalogue holds")
        .try_with(PROBE_SHEET)
        .expect("a valid sheet enters");
    let source = "graph g : App {\n  connector probe : Probe {\n    behavior = deterministic\n  }\n\n  operator relay {\n    on in { out = data }\n  }\n\n  in -> relay -> probe -> out\n  probe.err -> nothing\n  probe.exit -> nothing\n}\n";
    let compilation = compile(&[source], &registry).expect("the sheet resolves every port type");
    let probe = compilation
        .plan
        .nodes
        .iter()
        .find(|node| node.path.to_string() == "probe")
        .expect("the connector");
    assert_eq!(probe.ports.len(), 6, "the complete contract table travels");
    assert!(probe.ports.iter().all(|port| port.ty.is_some()));
}

#[test]
fn a_named_connector_edge_defers_by_name() {
    use rastok::connector::contract::{
        AttributeSpec, ConnectorContract, EvaluationSite, PortContract, PortDataType, PortTypeRule,
        Presence, ValueDomain,
    };
    use rastok::node::PortDirection;
    const PROBE_SHEET: ConnectorContract = ConnectorContract {
        id: "org.rastok.test/probe@1",
        name: "Probe",
        roles: rastok::connector::ConnectorDirection::Outbound,
        exchange: rastok::connector::ExchangeKind::Call,
        ports: &[
            PortContract {
                name: "in",
                direction: PortDirection::Input,

                ty: PortTypeRule::Fixed(PortDataType::Variant),
            },
            PortContract {
                name: "request",
                direction: PortDirection::Input,

                ty: PortTypeRule::Fixed(PortDataType::Variant),
            },
            PortContract {
                name: "out",
                direction: PortDirection::Output,

                ty: PortTypeRule::Fixed(PortDataType::Variant),
            },
            PortContract {
                name: "err",
                direction: PortDirection::Output,

                ty: PortTypeRule::Fixed(PortDataType::Variant),
            },
            PortContract {
                name: "response",
                direction: PortDirection::Output,

                ty: PortTypeRule::Fixed(PortDataType::Variant),
            },
            PortContract {
                name: "exit",
                direction: PortDirection::Output,

                ty: PortTypeRule::Fixed(PortDataType::Variant),
            },
        ],
        common: &[
            AttributeSpec {
                name: "behavior",
                presence: Presence::Required,
                domain: ValueDomain::Choice(&["deterministic"]),
                latest_site: EvaluationSite::Plan,
            },
            AttributeSpec {
                name: "effect",
                presence: Presence::Required,
                domain: ValueDomain::Choice(&["idempotent"]),
                latest_site: EvaluationSite::Plan,
            },
        ],
        selector: None,
    };
    let registry = ContractCatalog::try_m0()
        .expect("the standard catalogue holds")
        .try_with(PROBE_SHEET)
        .expect("a valid sheet enters");
    // The Outbound seam does not speak named connector ports yet:
    // wiring one refuses BY NAME instead of compiling into an
    // execution that silently answers on `out`.
    let source = "graph g : App {\n  connector probe : Probe {\n    behavior = deterministic\n  }\n\n  operator relay {\n    on in { out = data }\n  }\n\n  in -> relay\n  relay.out -> probe.request\n  probe.response -> out\n}\n";
    let bag = compile(&[source], &registry).expect_err("not yet executable");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().as_str() == "E-CHECK-DEFERRED"),
        "{bag:?}"
    );
}

// ===== the ordered fold and the braced form's spec semantics =====

#[test]
fn the_fold_follows_the_runtime_order() {
    // `data = 1` then `data.x = 2`: the runtime ends on a STRUCTURE —
    // the checker must too, whatever wrote data earlier.
    conformance_refuses("score = {\n        data = 1\n        data.x = 2\n      }");
    // The reverse order ends on the written int and conforms.
    compile(
        &[gauge_graph("score = {\n        data.x = 2\n        data = 1\n      }").as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("the final whole-data write decides");
}

#[test]
fn a_metadata_only_injection_still_carries_the_draft_struct() {
    // The draft is BORN a struct (`lab::draft`); patching only meta
    // does not change what crosses the pinned scalar input.
    let source = "graph g : App {\n  input alpha : int\n\n  operator o {\n    on a { out = data }\n  }\n  alpha -> o.a\n  o -> out\n}\n\nlab g {\n  simulation probing {\n    scenario s {\n      app.alpha = {meta.tag = \"x\"}\n      expect app.out\n    }\n  }\n}\n";
    let bag = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("the draft map breaches the int pin");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().as_str() == "E-PORT-TYPE"),
        "{bag:?}"
    );
}

#[test]
fn the_braced_record_is_physically_a_struct() {
    // Not cosmetic: Struct and Map are two domain values (canonical
    // tags 17 and 18). A braced record produces a STRUCT — asserted
    // on the envelope itself for all three interpreters' shared
    // path, and on the canonical seal below.
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Namespace, Value};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;

    let source = "graph g : App {\n  input in: variant\n  operator o {\n    on in {\n      out = {\n        v = 7\n      }\n    }\n  }\n  in -> o -> out\n}\n";
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
    execution
        .accept_input(
            &mut journal,
            IngressProposal {
                provenance: IngressProvenance::single(rastok::node::Path::new(["probe"]).unwrap()),
                draft: EnvelopeDraft {
                    port: rastok::node::Port::new("in").unwrap(),
                    data: Data::materialized(Value::Int(1)),
                    ext: Namespace::new(),
                },
                sequence: IngressSequence::Next,
                session: None,
            },
        )
        .expect("the injection lands");
    execution
        .run_ready(&mut journal)
        .expect("the drain completes");
    let output = &execution.outputs()[0];
    let Data::Materialized(Value::Struct(fields)) = output.envelope.data() else {
        panic!("a STRUCT, not a map: {:?}", output.envelope.data());
    };
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].0, "v");
    assert_eq!(fields[0].1, Value::Int(7));
    // And the canonical seal carries tag 15 (struct), not 16 (map):
    // find the emission record and walk emissions(23).envelope.data(5).
    let trace = rastok::golden::project(journal.records());
    let mut sealed_struct = false;
    for index in 0..trace.len() {
        let (tree, _) = rastok::canonical_cbor::decode(trace.record_bytes(index).unwrap())
            .expect("canonical bytes");
        let rastok::canonical_cbor::Value::Map(pairs) = tree else {
            continue;
        };
        let Some(rastok::canonical_cbor::Value::Array(emissions)) = pairs.get(&23) else {
            continue;
        };
        for emission in emissions {
            let rastok::canonical_cbor::Value::Array(parts) = emission else {
                continue;
            };
            let Some(rastok::canonical_cbor::Value::Map(form)) = parts.last() else {
                continue;
            };
            // Materialized data seals as [2, bytes(tagged_value)] —
            // the tag lives inside the embedded bytes.
            if let Some(rastok::canonical_cbor::Value::Array(form)) = form.get(&5)
                && let Some(rastok::canonical_cbor::Value::Bytes(inner)) = form.get(1)
                && let Ok((rastok::canonical_cbor::Value::Array(tagged), _)) =
                    rastok::canonical_cbor::decode(inner)
                && tagged.first() == Some(&rastok::canonical_cbor::Value::Uint(15))
            {
                sealed_struct = true;
            }
        }
    }
    assert!(sealed_struct, "the emission seals its data as tag 15");
}

#[test]
fn the_escape_gives_reserved_names_as_plain_fields() {
    // Business fields that happen to be named `data` or `meta` need
    // the explicit escape: `out = { data = { … } }` is the envelope
    // form whose whole-data write is a record — inside that record,
    // reserved names are ordinary fields (D-2026-08-09-1). Mocks
    // share this resolver with handler emissions and injections.
    let source = r#"
type ReservedPayload = struct { data: int, meta: struct { flag: bool } }

graph g : App {
  input in: variant
  operator o {
    on in {
      out = {
        data = {
          data = 7
          meta.flag = true
        }
      }
    }
  }
  in -> o -> out
}

lab g {
  simulation probing {
    scenario s {
      app.in = {v = 1}
      expect app.out where data is ReservedPayload && data.data == 7
      expect app.out where data is ReservedPayload && data.meta.flag == true
    }
  }
}
"#;
    lab_passes(source);
}

#[test]
fn an_empty_brace_is_an_empty_record() {
    // `{}` builds an EMPTY struct — never an identity (identity is
    // `.`). The injected payload must not leak through.
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Namespace, Value};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;

    let source = "graph g : App {\n  input in: variant\n  operator o {\n    on in { out = {} }\n  }\n  in -> o -> out\n}\n";
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
    execution
        .accept_input(
            &mut journal,
            IngressProposal {
                provenance: IngressProvenance::single(rastok::node::Path::new(["probe"]).unwrap()),
                draft: EnvelopeDraft {
                    port: rastok::node::Port::new("in").unwrap(),
                    data: Data::materialized(Value::Int(1)),
                    ext: Namespace::new(),
                },
                sequence: IngressSequence::Next,
                session: None,
            },
        )
        .expect("the injection lands");
    execution
        .run_ready(&mut journal)
        .expect("the drain completes");
    assert_eq!(
        execution.outputs()[0].envelope.data(),
        &Data::materialized(Value::Struct(Vec::new())),
        "an empty record, not the input"
    );
}

#[test]
fn a_whole_data_write_is_the_payload_itself() {
    // `{data = 1}` is the ENVELOPE form: the payload becomes the
    // integer 1 — never a struct with a field named `data`.
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Namespace, Value};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;

    let source = "graph g : App {\n  input in: variant\n  operator o {\n    on in { out = {data = 1} }\n  }\n  in -> o -> out\n}\n";
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
    execution
        .accept_input(
            &mut journal,
            IngressProposal {
                provenance: IngressProvenance::single(rastok::node::Path::new(["probe"]).unwrap()),
                draft: EnvelopeDraft {
                    port: rastok::node::Port::new("in").unwrap(),
                    data: Data::materialized(Value::String(String::from("gone"))),
                    ext: Namespace::new(),
                },
                sequence: IngressSequence::Next,
                session: None,
            },
        )
        .expect("the injection lands");
    execution
        .run_ready(&mut journal)
        .expect("the drain completes");
    assert_eq!(
        execution.outputs()[0].envelope.data(),
        &Data::materialized(Value::Int(1)),
        "the payload itself"
    );
}

#[test]
fn a_mixed_brace_refuses_with_the_dedicated_diagnostic() {
    // An ordinary field beside a reserved root is never silently
    // reinterpreted — E-BRACE-MIXED names the offending field.
    let source = "graph g : App {\n  operator o {\n    on in {\n      out = {\n        v = 1\n        meta.flag = true\n      }\n    }\n  }\n  in -> o -> out\n}\n";
    let bag = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("the mix refuses");
    assert!(
        bag.diagnostics().iter().any(|diagnostic| {
            diagnostic.code().as_str() == "E-BRACE-MIXED"
                && diagnostic
                    .fields()
                    .iter()
                    .any(|(name, value)| *name == "field" && *value == "v")
        }),
        "the dedicated code, naming the field: {bag:?}"
    );
}

#[test]
fn a_block_entry_carries_its_root_into_the_classification() {
    // `ordinary { … }` beside `meta.*` is a MIX — and the diagnostic
    // names the block, because a sub-block's root is its name, not
    // an empty string.
    let source = "graph g : App {\n  operator o {\n    on in {\n      out = {\n        ordinary { x = 1 }\n        meta.flag = true\n      }\n    }\n  }\n  in -> o -> out\n}\n";
    let bag = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("the mix refuses");
    assert!(
        bag.diagnostics().iter().any(|diagnostic| {
            diagnostic.code().as_str() == "E-BRACE-MIXED"
                && diagnostic
                    .fields()
                    .iter()
                    .any(|(name, value)| *name == "field" && *value == "ordinary")
        }),
        "the block's name is the offending field: {bag:?}"
    );
    // And a `meta { … }` block ALONE still classifies as the
    // envelope form — then refuses as the DEAD block spelling with
    // its migration (dotted `meta.field = …` entries), never
    // silently a record (D-2026-08-12-1).
    let source = "graph g : App {\n  operator o {\n    on in {\n      out = {\n        meta { flag = true }\n      }\n    }\n  }\n  in -> o -> out\n}\n";
    let bag = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("the dead block refuses");
    assert!(
        bag.diagnostics().iter().any(|diagnostic| {
            diagnostic.code().as_str() == "E-CONTRACT-ATTR"
                && diagnostic
                    .message()
                    .contains("`meta { … }` is no longer a form")
        }),
        "the migration speaks on the envelope side too: {bag:?}"
    );
}

#[test]
fn identity_re_emits_the_materialized_envelope_whole() {
    // `out = .` — the exact re-emission: payload AND writable
    // metadata cross untouched. (The encoded twin lives in
    // `data_materializes_only_on_demand`.)
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, MetaValue, Namespace, Scalar, Value};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;

    let source = "graph g : App {\n  input in: variant\n  operator o {\n    on in { out = . }\n  }\n  in -> o -> out\n}\n";
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
    let mut app = Namespace::new();
    // The one ext field this plan's schema declares — the standard
    // `content_type` (inject validates the zone, D-2026-08-10-1).
    app.insert(
        String::from("content_type"),
        MetaValue::Scalar(Scalar::String(String::from("text/x-probe"))),
    );
    execution
        .accept_input(
            &mut journal,
            IngressProposal {
                provenance: IngressProvenance::single(rastok::node::Path::new(["probe"]).unwrap()),
                draft: EnvelopeDraft {
                    port: rastok::node::Port::new("in").unwrap(),
                    data: Data::materialized(Value::Struct(vec![(
                        String::from("v"),
                        Value::Int(1),
                    )])),
                    ext: app,
                },
                sequence: IngressSequence::Next,
                session: None,
            },
        )
        .expect("the injection lands");
    execution
        .run_ready(&mut journal)
        .expect("the drain completes");
    let output = &execution.outputs()[0];
    assert_eq!(
        output.envelope.data(),
        &Data::materialized(Value::Struct(vec![(String::from("v"), Value::Int(1),)])),
        "the payload crosses untouched"
    );
    assert_eq!(
        output.envelope.meta().ext().get("content_type"),
        Some(&MetaValue::Scalar(Scalar::String(String::from(
            "text/x-probe"
        )))),
        "the writable metadata rides along"
    );
}

#[test]
fn an_empty_nested_record_is_a_value_not_an_absence() {
    // `parent = {}` writes an EMPTY STRUCT under `parent` — a
    // leaf-splice alone would write nothing and the field would
    // vanish. Every nesting and both braced forms hold it.
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Namespace, Value};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;

    let run = |body: &str| {
        let source = format!(
            "graph g : App {{\n  input in: variant\n  operator o {{\n    on in {{ out = {body} }}\n  }}\n  in -> o -> out\n}}\n"
        );
        let compilation = compile(
            &[source.as_str()],
            &ContractCatalog::try_m0().expect("the standard catalogue holds"),
        )
        .expect("a valid plan");
        let mut journal = MemJournal::new(GraphVersion(1));
        let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
        execution
            .accept_input(
                &mut journal,
                IngressProposal {
                    provenance: IngressProvenance::single(
                        rastok::node::Path::new(["probe"]).unwrap(),
                    ),
                    draft: EnvelopeDraft {
                        port: rastok::node::Port::new("in").unwrap(),
                        data: Data::materialized(Value::Int(1)),
                        ext: Namespace::new(),
                    },
                    sequence: IngressSequence::Next,
                    session: None,
                },
            )
            .expect("the injection lands");
        execution
            .run_ready(&mut journal)
            .expect("the drain completes");
        execution.outputs()[0].envelope.data().clone()
    };
    let empty = || Value::Struct(Vec::new());
    // The record form.
    assert_eq!(
        run("{ parent = {} }"),
        Data::materialized(Value::Struct(vec![(String::from("parent"), empty())])),
    );
    // Two levels down.
    assert_eq!(
        run("{ parent = { child = {} } }"),
        Data::materialized(Value::Struct(vec![(
            String::from("parent"),
            Value::Struct(vec![(String::from("child"), empty())]),
        )])),
    );
    // The envelope form's whole-data record.
    assert_eq!(
        run("{ data = { parent = {} } }"),
        Data::materialized(Value::Struct(vec![(String::from("parent"), empty())])),
    );
}

#[test]
fn the_empty_record_travels_and_hashes_stably() {
    // The empty record remains a useful boundary case of the complete v7
    // struct family: it survives the package round trip, revalidates, and its
    // hash is deterministic across compiles.
    let source = "graph g : App {\n  input in: variant\n  operator o {\n    on in { out = { parent = {} } }\n  }\n  in -> o -> out\n}\n";
    let first = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let second = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    assert_eq!(first.hash, second.hash, "the hash is stable");
    let bytes = rastok::plan::encode(&first.plan, &first.hash);
    // `decode` re-validates: the empty-record literal is inside the
    // expressible subset, so the trip is total.
    let (_, hash) = rastok::plan::decode(&bytes).expect("the package round-trips");
    assert_eq!(hash, first.hash, "one identity across the trip");
}

#[test]
fn an_injection_holds_the_empty_record_too() {
    // The scenario builder and the machine share the same structural
    // value. A variant boundary is intentional here: the test is about
    // preserving an empty nested record, not inferring its schema.
    let source = r#"
type HollowPayload = struct { hollow: struct { } }

graph g : App {
  input in: variant
  output out: variant
  operator relay {
    on in { out = data }
  }
  in -> relay -> out
}

lab g {
  simulation probing {
    scenario s {
      app.in = { hollow = {} }
      expect app.out where data is HollowPayload
    }
  }
}
"#;
    lab_passes(source);
}

#[test]
fn a_computed_overflow_faults_at_the_pin() {
    // The reviewer's runtime escape: `data + 2147483647` with data=1
    // types as int and passes every static gate, but the VALUE
    // leaves the 32-bit contract. The emission's construction now
    // judges it like a state-cell write. This is an engine/program fault,
    // not the E in an Operator's optional `Result<R, E>` surface: the
    // transaction aborts and NOTHING crosses the pinned output.
    let source = r#"
graph g : App {
  input feed : int
  output result : int

  operator o {
    input evt : int
    output score : int

    on evt {
      score = data + 2147483647
    }
  }

  feed -> o.evt
  o.score -> result
}

lab g {
  simulation probing {
    scenario s {
      app.feed = 1
      expect 0 app.result
    }
  }
}
"#;
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid unit");
    let runs = rastok::lab::run(
        &compilation.plan,
        rastok::plan::GraphVersion(1),
        &compilation.labs[0],
    );
    assert!(!runs[0].report.passed());
    assert!(
        runs[0]
            .report
            .failures
            .iter()
            .any(|failure| failure.contains("a step faulted")),
        "the fault reaches supervision: {:#?}",
        runs[0].report.failures
    );
}

#[test]
fn a_defective_sheet_is_held_at_the_door() {
    use rastok::connector::contract::ContractValidationError;
    use rastok::connector::contract::{
        ConnectorContract, PortContract, PortDataType, PortTypeRule,
    };
    use rastok::node::PortDirection;
    const MISDIRECTED: ConnectorContract = ConnectorContract {
        id: "org.rastok.test/bad@1",
        name: "Bad",
        roles: rastok::connector::ConnectorDirection::Outbound,
        exchange: rastok::connector::ExchangeKind::Call,
        ports: &[PortContract {
            name: "out",
            direction: PortDirection::Input,

            ty: PortTypeRule::Fixed(PortDataType::Variant),
        }],
        common: &[],
        selector: None,
    };
    const CONFLICTING: ConnectorContract = ConnectorContract {
        id: "org.rastok.test/bad@1",
        name: "Bad",
        roles: rastok::connector::ConnectorDirection::Outbound,
        exchange: rastok::connector::ExchangeKind::Call,
        ports: &[
            PortContract {
                name: "request",
                direction: PortDirection::Input,

                ty: PortTypeRule::Fixed(PortDataType::Variant),
            },
            PortContract {
                name: "request",
                direction: PortDirection::Output,

                ty: PortTypeRule::Fixed(PortDataType::Variant),
            },
        ],
        common: &[],
        selector: None,
    };
    // A default port against its implicit direction — the exact
    // defect that would have split the checker from the validator
    // through the old ContractCatalog fallback.
    assert_eq!(
        ContractCatalog::try_m0()
            .expect("the standard catalogue holds")
            .try_with(MISDIRECTED)
            .unwrap_err(),
        ContractValidationError::MisdirectedDefault("out")
    );
    // One name in both directions.
    assert_eq!(
        ContractCatalog::try_m0()
            .expect("the standard catalogue holds")
            .try_with(CONFLICTING)
            .unwrap_err(),
        ContractValidationError::ConflictingPort("request")
    );
    // The shipped M0 sheet passes its own door.
    ContractCatalog::try_m0()
        .expect("the standard catalogue holds")
        .try_with(rastok::connector::stdlib::PROCESS)
        .expect("the Process sheet is valid");
}

#[test]
fn boundary_outputs_carry_their_port() {
    // Two named outputs are two different FACTS: the business API
    // answers (port, envelope) pairs, not an anonymous stream the
    // caller would have to re-derive from the plan.
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Namespace, Value};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;

    let graph = &SORTER[..SORTER.find("lab ").expect("the lab block")];
    let compilation = compile(
        &[graph],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
    execution
        .accept_input(
            &mut journal,
            IngressProposal {
                provenance: IngressProvenance::single(rastok::node::Path::new(["probe"]).unwrap()),
                draft: EnvelopeDraft {
                    port: rastok::node::Port::new("in").unwrap(),
                    data: Data::materialized(Value::Int(1)),
                    ext: Namespace::new(),
                },
                sequence: IngressSequence::Next,
                session: None,
            },
        )
        .expect("the injection lands");
    execution
        .run_ready(&mut journal)
        .expect("the drain completes");
    let ports: Vec<&str> = execution
        .outputs()
        .iter()
        .map(|output| output.port.name())
        .collect();
    assert_eq!(
        ports,
        ["high", "low"],
        "each envelope names the boundary port it left through"
    );
    assert!(
        execution
            .outputs()
            .iter()
            .all(|output| output.envelope.data() == execution.outputs()[0].envelope.data()),
        "one fan-out, two named exits"
    );
}

// ===== the dynamic barrier — every path to a pin is judged =====

#[test]
fn a_raw_ingress_holds_the_pin_before_any_append() {
    // The reviewer's escape: the raw API accepted a wrong-typed
    // draft and JOURNALED it. The pins are judged before any append
    // — replay never meets a record a pin refuses.
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Namespace, Value};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;

    let source = "graph g : App {\n  input alpha : int\n\n  operator o {\n    on a { out = data }\n  }\n  alpha -> o.a\n  o -> out\n}\n";
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
    let submission = IngressProposal {
        provenance: IngressProvenance::single(rastok::node::Path::new(["probe"]).unwrap()),
        draft: EnvelopeDraft {
            port: rastok::node::Port::new("alpha").unwrap(),
            data: Data::materialized(Value::String(String::from("wrong"))),
            ext: Namespace::new(),
        },
        sequence: IngressSequence::Next,
        session: None,
    };
    execution
        .accept_input(&mut journal, submission)
        .expect_err("a string draft cannot enter an int input");
    assert_eq!(journal.records().len(), 0, "refused BEFORE the append");
}

#[test]
fn an_unchanged_pass_through_holds_the_pin_at_run() {
    // The identity makes the boundary input int too. A string supplied
    // by the world is therefore refused at ingress, before a handler
    // or journal record can exist.
    let source = r#"
graph g : App {
  output result : int

  operator o {
    output score : int

    on in {
      score = .
    }
  }

  in -> o
  o.score -> result
}

lab g {
  simulation probing {
    scenario s {
      app.in = "wrong"
    }
  }
}
"#;
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("the graph has one resolved int flow");
    let runs = rastok::lab::run(
        &compilation.plan,
        rastok::plan::GraphVersion(1),
        &compilation.labs[0],
    );
    assert!(
        runs[0]
            .report
            .failures
            .iter()
            .any(|failure| failure.contains("injection was refused"))
    );
    assert!(runs[0].records.is_empty(), "the journal stays untouched");
}

#[test]
fn a_typed_destination_holds_against_an_untyped_source() {
    // The formerly "untyped" source is inferred from the destination.
    // The graph has one int flow, so a string supplied by the world is
    // refused at ingress rather than discovered after execution.
    let source = r#"
graph g : App {
  output result : int

  operator o {
    on in {
      out = data
    }
  }

  in -> o
  o.out -> result
}

lab g {
  simulation probing {
    scenario s {
      app.in = "wrong"
    }
  }
}
"#;
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("the destination constrains the complete flow");
    let runs = rastok::lab::run(
        &compilation.plan,
        rastok::plan::GraphVersion(1),
        &compilation.labs[0],
    );
    assert!(
        runs[0]
            .report
            .failures
            .iter()
            .any(|failure| failure.contains("injection was refused"))
    );
    assert!(runs[0].records.is_empty(), "the journal stays untouched");
}

#[test]
fn a_connector_reply_holds_the_destination_pin() {
    // Process(lines).out is string. An int destination is impossible
    // independently of any driver outcome, so B2 rejects the edge
    // before an Execution or journal exists.
    let source = r#"
graph g : App {
  input in: variant
  connector shell : Process {
    mode = job ; command = "cat"
    codec = lines
    idempotent = true; behavior = deterministic
  }

  operator gauge {
    input evt : int

    on evt {
      out = data
    }
  }

  in -> shell
  shell.out -> gauge.evt
  gauge -> out
}

lab g {
  simulation probing {
    mock shell {
      on in {
        out = {v = 1}
        exit = Exited { exit_code = 0, signal = null }
      }
    }

    scenario s {
      app.in = "go"
      expect 0 app.out
      expect app.err
    }
  }
}
"#;
    let bag = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("string cannot feed an int port");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().as_str() == "E-PORT-TYPE")
    );
}

// ===== the validator holds pinned edges =====

#[test]
fn the_validator_refuses_mismatched_edge_pins() {
    use rastok::plan::{PlanValidationError, ValidatedExecutionPlan};
    let compiled = || {
        compile(
            &[TYPED],
            &ContractCatalog::try_m0().expect("the standard catalogue holds"),
        )
        .expect("a valid plan")
        .plan
        .into_inner()
    };
    // Node target: retune `gauge.evt` to int under a string source.
    let mut plan = compiled();
    let gauge = plan
        .nodes
        .iter_mut()
        .find(|node| node.path.to_string() == "gauge")
        .expect("the operator");
    let evt = gauge
        .ports
        .iter_mut()
        .find(|decl| decl.port.name() == "evt")
        .expect("the pinned input");
    evt.ty = Some(rastok::datatype::DataType::INT);
    assert!(matches!(
        ValidatedExecutionPlan::try_new(plan).unwrap_err(),
        PlanValidationError::MismatchedEdgePins { port, expected, found }
            if port.name() == "evt"
                && expected == rastok::datatype::DataType::INT
                && found == rastok::datatype::DataType::String
    ));
    // Boundary target: the gauge fixture wires `meter.score : int`
    // into `.measure : int` — retune the boundary side to string.
    let gauge = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/gauge.rkg"),
    )
    .expect("the example reads");
    let mut plan = compile(
        &[gauge.as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan")
    .plan
    .into_inner();
    let measure = plan.nodes[0]
        .ports
        .iter_mut()
        .find(|decl| decl.port.name() == "measure")
        .expect("the pinned output");
    measure.ty = Some(rastok::datatype::DataType::String);
    assert!(matches!(
        ValidatedExecutionPlan::try_new(plan).unwrap_err(),
        PlanValidationError::MismatchedEdgePins { port, .. } if port.name() == "measure"
    ));
}

#[test]
fn a_named_constant_answers_like_its_literal() {
    // `val huge = 2147483648` then `score = huge` must refuse exactly
    // like the literal — the visible constants feed the bound check.
    let source = "graph g : App {\n  operator o {\n    val huge = 2147483648\n    output score : int\n    on in { score = huge }\n  }\n  in -> o\n  o.score -> out\n}\n";
    let bag = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("the alias breaches like the literal");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().as_str() == "E-PORT-TYPE"),
        "{bag:?}"
    );
}

// ===== round five — variant coherence, fault atomicity, the relay =====

#[test]
fn an_explicit_variant_is_dynamic_not_an_inference_hole() {
    // `variant` is a resolved logical type. Precise values can enter
    // it, but a dynamic value cannot enter a precise port without an
    // explicit narrowing operation.
    let flexible = "graph g : App {\n  input in: variant\n  operator o {\n    output flexible : variant\n    on in { flexible = 1 }\n  }\n  in -> o\n  o.flexible -> out\n}\n";
    compile(
        &[flexible],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("an int through a variant pin");

    let variant_to_int = "graph g : App {\n  input in: variant\n  operator a {\n    output flexible : variant\n    on in { flexible = data }\n  }\n  operator b {\n    input evt : int\n    on evt { out = data }\n  }\n  in -> a\n  a.flexible -> b.evt\n  b -> out\n}\n";
    let bag = compile(
        &[variant_to_int],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("variant cannot silently narrow to int");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().as_str() == "E-PORT-TYPE")
    );

    let int_to_variant = "graph g : App {\n  input in: variant\n  operator a {\n    output score : int\n    on in { score = 1 }\n  }\n  operator b {\n    input evt : variant\n    on evt { out = data }\n  }\n  in -> a\n  a.score -> b.evt\n  b -> out\n}\n";
    let compilation = compile(
        &[int_to_variant],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("int is assignable to variant");

    // The same rule holds for a raw plan re-earning the type after
    // the trip — the directional int-to-variant rule is preserved.
    let bytes = rastok::plan::encode(&compilation.plan, &compilation.hash);
    let (decoded, _) = rastok::plan::decode(&bytes).expect("the package opens");
    rastok::plan::ValidatedExecutionPlan::try_new(decoded.into_inner())
        .expect("the validator applies the same variant rule");
}

#[test]
fn an_operator_err_name_does_not_synthesize_a_runtime_producer() {
    // `err` is a convention, not a mandatory capability. With no explicit
    // emission, this ordinary output can infer `int` from its edge; an engine
    // fault never crosses it.
    let source = r#"
graph g : App {
  input in : variant

  operator source {
    on in where data is string { out = data as string }
  }

  operator sink {
    input evt : int
    on evt { out = data }
  }

  in -> source
  source.err -> sink.evt
  source -> out
  sink -> out
}
"#;
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("the name err carries no hidden producer type");
    let source = compilation
        .plan
        .plan()
        .nodes
        .iter()
        .position(|node| node.path.to_string() == "source")
        .and_then(|index| {
            compilation
                .plan
                .resolved_ports()
                .node(rastok::node::NodeIndex::new(u32::try_from(index).ok()?))
        })
        .and_then(|ports| ports.iter().find(|port| port.port().name() == "err"))
        .expect("the wired ordinary port resolves");
    assert_eq!(source.ty(), &rastok::datatype::DataType::INT);
}

#[test]
fn an_explicit_operator_err_is_an_ordinary_domain_output() {
    let source = r#"
type Failure = union { Rejected { reason: string } }

graph g : App {
  input in : string
  output rejected : Failure

  operator decide {
    input in : string
    output err : Failure
    on in { err = Rejected { reason = "no" } }
  }

  in -> decide
  decide.err -> rejected
}

lab g {
  simulation domain_result {
    scenario rejected {
      app.in = "request"
      expect app.rejected where data is Rejected && data.reason == "no"
    }
  }
}
"#;
    lab_passes(source);
}

#[test]
fn a_decode_error_cannot_cross_a_pin() {
    // Process.err is variant in the B2 bridge. It cannot feed an int
    // destination without narrowing, regardless of which failure kind
    // might eventually be emitted.
    let source = r#"
graph g : App {
  connector shell : Process {
    mode = job ; command = "cat"
    codec = lines
    idempotent = true; behavior = deterministic
  }

  operator sink {
    input evt : int
    on evt { out = data }
  }

  in -> shell
  shell.err -> sink.evt
  shell.out -> out
  sink -> out
}

lab g {
  simulation probing {
    mock shell {
      on in {
        out = .
        exit = Exited { exit_code = 0, signal = null }
      }
    }

    scenario s {
      app.in = {v = 1}
      expect 0 app.out
    }
  }
}
"#;
    let bag = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("variant cannot silently narrow to int");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().as_str() == "E-PORT-TYPE")
    );
}

#[test]
fn the_bare_data_relay_preserves_the_logical_type() {
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Namespace, Value};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;
    use std::collections::BTreeMap;

    let source = "graph g : App {\n  input in: variant\n  operator o {\n    on in { out = data }\n  }\n  in -> o -> out\n}\n";
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let relay = |data: Value| {
        let mut journal = MemJournal::new(GraphVersion(1));
        let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
        execution
            .accept_input(
                &mut journal,
                IngressProposal {
                    provenance: IngressProvenance::single(
                        rastok::node::Path::new(["probe"]).unwrap(),
                    ),
                    draft: EnvelopeDraft {
                        port: rastok::node::Port::new("in").unwrap(),
                        data: Data::materialized(data),
                        ext: Namespace::new(),
                    },
                    sequence: IngressSequence::Next,
                    session: None,
                },
            )
            .expect("the injection lands");
        execution
            .run_ready(&mut journal)
            .expect("the drain completes");
        execution.outputs()[0].envelope.data().clone()
    };
    // Struct in, Struct out — tag 15 stays tag 15.
    let sent = Value::Struct(vec![(String::from("field"), Value::Int(7))]);
    assert!(
        matches!(relay(sent), Data::Materialized(Value::Struct(_))),
        "a bare relay must not retype a struct"
    );
    // Map in, Map out — tag 16 stays tag 16.
    let mut entries = BTreeMap::new();
    entries.insert(String::from("k"), Value::Int(1));
    assert!(
        matches!(
            relay(Value::Map(entries)),
            Data::Materialized(Value::Map(_))
        ),
        "a bare relay must not retype a map"
    );
}

#[test]
fn an_ingress_pin_violation_is_a_named_error() {
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Namespace, Value};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::{Execution, ExecutionFault};

    let source = "graph g : App {\n  input alpha : int\n\n  operator o {\n    on a { out = data }\n  }\n  alpha -> o.a\n  o -> out\n}\n";
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
    let error = execution
        .accept_input(
            &mut journal,
            IngressProposal {
                provenance: IngressProvenance::single(rastok::node::Path::new(["probe"]).unwrap()),
                draft: EnvelopeDraft {
                    port: rastok::node::Port::new("alpha").unwrap(),
                    data: Data::materialized(Value::String(String::from("wrong"))),
                    ext: Namespace::new(),
                },
                sequence: IngressSequence::Next,
                session: None,
            },
        )
        .unwrap_err();
    // The CLIENT's value is wrong, not the plan — the error says so
    // by name, and its structure survives: the submitted ingress AND
    // the endpoint whose pin actually refused (here the ingress
    // itself; a fan-out destination names itself instead).
    assert!(matches!(
        error,
        ExecutionFault::IngressPinViolation { ingress, rejected_at, .. }
            if ingress.name() == "alpha"
                && rejected_at.node == rastok::node::NodeIndex::ROOT
                && rejected_at.port.name() == "alpha"
    ));
}

#[test]
fn the_lab_builder_seals_structs_before_a_typed_mock_reply() {
    // The Lab draft is held to tag 15. The lines mock answers with
    // a string because its reply must conform to Process.out.
    let source = r#"
graph g : App {
  input in: variant
  connector shell : Process {
    mode = job ; command = "cat"
    codec = lines
    idempotent = true; behavior = deterministic
  }

  operator relay {
    on in { out = "ping" }
  }

  in -> relay -> shell -> out
  shell.err -> nothing
  shell.exit -> nothing
}

lab g {
  simulation probing {
    mock shell {
      on in {
        out = "reply"
        exit = Exited { exit_code = 0, signal = null }
      }
    }

    scenario s {
      app.in = {field = 7}
      expect app.out
    }
  }
}
"#;
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid unit");
    let runs = rastok::lab::run(
        &compilation.plan,
        rastok::plan::GraphVersion(1),
        &compilation.labs[0],
    );
    let run = &runs[0];
    assert!(run.report.passed(), "{:#?}", run.report.failures);
    let trace = rastok::golden::project(&run.records);
    let tagged_struct = |bytes: &[u8]| {
        let Ok((rastok::canonical_cbor::Value::Array(tagged), _)) =
            rastok::canonical_cbor::decode(bytes)
        else {
            return false;
        };
        tagged.first() == Some(&rastok::canonical_cbor::Value::Uint(15))
    };
    let mut inbound_struct = false;
    for index in 0..trace.len() {
        let (tree, _) = rastok::canonical_cbor::decode(trace.record_bytes(index).unwrap())
            .expect("canonical bytes");
        let rastok::canonical_cbor::Value::Map(pairs) = tree else {
            continue;
        };
        // The INGRESS record: the Lab draft's data seals as a struct.
        if let Some(rastok::canonical_cbor::Value::Map(form)) = pairs.get(&8)
            && let Some(rastok::canonical_cbor::Value::Array(form)) = form.get(&5)
            && let Some(rastok::canonical_cbor::Value::Bytes(inner)) = form.get(1)
            && tagged_struct(inner)
        {
            inbound_struct = true;
        }
    }
    assert!(inbound_struct, "the Lab draft seals tag 15");
}

#[test]
fn the_validator_reads_the_table_and_gates_the_capability() {
    // Two DISTINCT refusals prove the table is read without any ContractCatalog:
    // Process cannot grow a port beyond its resolved contract, while a
    // referenced row absent from the table refuses by ignorance.
    use rastok::datatype::DataType;
    use rastok::node::PortDirection;
    use rastok::plan::{
        Destination, Endpoint, NodeKind, PortDecl, RouteSelection, ValidatedExecutionPlan,
    };
    let source = "graph g : App {\n  input in: string\n  output out: string\n  connector probe : Process {\n    mode = job ; command = \"cat\"\n    codec = lines\n    idempotent = true; behavior = deterministic\n  }\n  in -> probe -> out\n  probe.err -> nothing\n  probe.exit -> nothing\n}\n";
    let mut plan = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("the Process contract compiles")
    .plan
    .into_inner();
    let probe_slot = plan
        .nodes
        .iter()
        .position(|node| node.path.to_string() == "probe")
        .expect("the connector");
    let probe = &mut plan.nodes[probe_slot];
    probe.ports.push(PortDecl {
        port: rastok::node::Port::new("request").unwrap(),
        direction: PortDirection::Input,

        ty: Some(DataType::String),
        annotations: Default::default(),
    });
    probe
        .ports
        .sort_by(|left, right| left.key().cmp(&right.key()));
    let NodeKind::Graph(graph) = &mut plan.nodes[0].body else {
        panic!("App Graph")
    };
    let input = graph
        .wiring
        .iter_mut()
        .find(|rule| rule.source.port.name() == "in")
        .unwrap();
    let RouteSelection::All(destinations) = &mut input.selection else {
        panic!("unconditional input")
    };
    destinations.push(Destination::Port(Endpoint {
        node: rastok::node::NodeIndex::new(probe_slot as u32),
        port: rastok::node::Port::new("request").unwrap(),
    }));
    destinations.sort();
    let error = ValidatedExecutionPlan::try_new(plan.clone()).unwrap_err();
    assert!(matches!(
        &error,
        rastok::plan::PlanValidationError::UnexpectedContractPort { node, port }
            if node.to_string() == "probe" && port.name() == "request"
    ));
    // A port the table does NOT know refuses by ignorance instead —
    // the distinction is what proves the table answered.
    let NodeKind::Graph(graph) = &mut plan.nodes[0].body else {
        panic!("App Graph")
    };
    let input = graph
        .wiring
        .iter_mut()
        .find(|rule| rule.source.port.name() == "in")
        .unwrap();
    let RouteSelection::All(destinations) = &mut input.selection else {
        panic!("unconditional input")
    };
    let ghost = destinations
        .iter_mut()
        .find_map(|destination| match destination {
            Destination::Port(endpoint) if endpoint.port.name() == "request" => Some(endpoint),
            _ => None,
        })
        .expect("the spliced destination");
    ghost.port = rastok::node::Port::new("ghost").unwrap();
    destinations.sort();
    plan.nodes[probe_slot]
        .ports
        .retain(|port| port.port.name() != "request");
    assert!(matches!(
        ValidatedExecutionPlan::try_new(plan).unwrap_err(),
        rastok::plan::PlanValidationError::WrongPortDirection { port, .. } if port.name() == "ghost"
    ));
}

// ===== round six — the witness, the capability gate, the paths =====

#[test]
fn the_struct_witness_survives_every_equivalent_spelling() {
    // The logical type rides the VALUE through the Rastok expression bridge — not
    // an AST special case: a local binding and a ternary preserve it
    // exactly like the bare relay.
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Namespace, Value};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;
    use std::collections::BTreeMap;

    let relay = |body: &str, data: Value| {
        let source = format!(
            "graph g : App {{\n  input in: variant\n  operator o {{\n    on in {{\n      {body}\n    }}\n  }}\n  in -> o -> out\n}}\n"
        );
        let compilation = compile(
            &[source.as_str()],
            &ContractCatalog::try_m0().expect("the standard catalogue holds"),
        )
        .expect("a valid plan");
        let mut journal = MemJournal::new(GraphVersion(1));
        let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
        execution
            .accept_input(
                &mut journal,
                IngressProposal {
                    provenance: IngressProvenance::single(
                        rastok::node::Path::new(["probe"]).unwrap(),
                    ),
                    draft: EnvelopeDraft {
                        port: rastok::node::Port::new("in").unwrap(),
                        data: Data::materialized(data),
                        ext: Namespace::new(),
                    },
                    sequence: IngressSequence::Next,
                    session: None,
                },
            )
            .expect("the injection lands");
        execution
            .run_ready(&mut journal)
            .expect("the drain completes");
        execution.outputs()[0].envelope.data().clone()
    };
    let a_struct = || Value::Struct(vec![(String::from("field"), Value::Int(7))]);
    let a_map = || {
        let mut entries = BTreeMap::new();
        entries.insert(String::from("k"), Value::Int(1));
        Value::Map(entries)
    };
    for body in [
        "out = data",
        "val copy = data\n      out = copy",
        "out = true ? data : data",
    ] {
        assert!(
            matches!(
                relay(body, a_struct()),
                Data::Materialized(Value::Struct(_))
            ),
            "`{body}` must keep a struct a struct"
        );
        assert!(
            matches!(relay(body, a_map()), Data::Materialized(Value::Map(_))),
            "`{body}` must keep a map a map"
        );
    }
}

#[test]
fn a_mock_relay_keeps_the_struct_witness() {
    // A mock is checked against the same connector pin as a real Driver.
    // Each JSONL line is one variant emission, never a batch carrier.
    let source = r#"
graph g : App {
  input in: variant
  connector shell : Process {
    mode = job ; command = "cat"
    codec = jsonl
    idempotent = true; behavior = deterministic
  }

  operator relay {
    on in { out = "ping" }
  }

  in -> relay -> shell -> out
  shell.err -> nothing
  shell.exit -> nothing
}

lab g {
  simulation probing {
    mock shell {
      on in {
        out = {"v": 1}
        exit = Exited { exit_code = 0, signal = null }
      }
    }

    scenario s {
      app.in = {"field": 7}
      expect app.out
    }
  }
}
"#;
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid unit");
    let runs = rastok::lab::run(
        &compilation.plan,
        rastok::plan::GraphVersion(1),
        &compilation.labs[0],
    );
    assert!(runs[0].report.passed(), "{:#?}", runs[0].report.failures);
}

#[test]
fn an_encoded_bare_relay_passes_the_representation_through() {
    // DECIDED: `out = data` on an ENCODED input relays the
    // representation — bytes, encoding, and content-type hint —
    // before any Rastok expression binding materializes. An Avro relay therefore
    // works; reading an Avro FIELD still faults, typed.
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Encoding};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;

    let source = "graph g : App {\n  input in: variant\n  operator o {\n    on in { out = data }\n  }\n  in -> o -> out\n}\n";
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
    execution
        .accept_input(
            &mut journal,
            IngressProposal {
                provenance: IngressProvenance::single(rastok::node::Path::new(["probe"]).unwrap()),
                draft: EnvelopeDraft {
                    port: rastok::node::Port::new("in").unwrap(),
                    data: Data::encoded(Encoding::ArrowIpc, *b"\x01\x02"),
                    ext: opaque_ext(),
                },
                sequence: IngressSequence::Next,
                session: None,
            },
        )
        .expect("the injection lands");
    execution
        .run_ready(&mut journal)
        .expect("an Avro RELAY works");
    let output = &execution.outputs()[0];
    assert!(
        matches!(
            output.envelope.data(),
            Data::Encoded { encoding: Encoding::ArrowIpc, bytes, .. } if bytes.as_ref() == b"\x01\x02"
        ),
        "the representation passes through: {:?}",
        output.envelope.data()
    );
    assert_eq!(
        output.envelope.meta().ext().get("content_type"),
        Some(&rastok::envelope::MetaValue::Scalar(
            rastok::envelope::Scalar::String(String::from("application/vnd.apache.arrow.stream"))
        )),
        "the content type rides the ext zone"
    );
}

#[test]
fn a_spawn_failure_cannot_cross_a_pin() {
    // The exact failure kind is irrelevant to the graph type: the
    // variant error port cannot enter an int input without narrowing.

    let source = "graph g : App {\n  connector shell : Process {\n    mode = job ; command = \"/definitely/not/a/binary\"\n    codec = lines\n    idempotent = true; behavior = deterministic\n  }\n\n  operator sink {\n    input evt : int\n    on evt { out = data }\n  }\n\n  in -> shell\n  shell.err -> sink.evt\n  shell.out -> out\n  sink -> out\n}\n";
    let bag = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("variant cannot silently narrow to int");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().as_str() == "E-PORT-TYPE")
    );
}

#[test]
fn a_timeout_error_cannot_cross_a_pin() {
    // Scheduler failures have the same resolved variant port as
    // driver failures, so this impossible edge is rejected statically.
    let source = r#"
graph g : App {
  connector shell : Process {
    mode = job ; command = "cat"
    codec = lines
    timeout = duration("50ms")
    idempotent = true; behavior = deterministic
  }

  operator sink {
    input evt : int
    on evt { out = data }
  }

  in -> shell
  shell.err -> sink.evt
  shell.out -> out
  sink -> out
}

lab g {
  simulation probing {
    mock shell {
      on in { out = nothing }
    }

    scenario s {
      app.in = "go"
      advance duration("1s")
      expect 0 app.out
    }
  }
}
"#;
    let bag = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("variant cannot silently narrow to int");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().as_str() == "E-PORT-TYPE")
    );
}

#[test]
fn a_struct_initializer_cannot_enter_an_int_state_cell() {
    // V7 carries struct constants, but the resolved state-cell type still
    // judges the initializer before a hand-built plan can become executable.
    use rastok::plan::{PlanValidationError, ValidatedExecutionPlan};
    let source = "graph g : App {\n  input in: variant\n  operator relay {\n    var seen : int = 0\n    on in { seen = seen + 1\n      out = data }\n  }\n  in -> relay -> out\n}\n";
    let mut plan = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan")
    .plan
    .into_inner();
    let relay = plan
        .nodes
        .iter_mut()
        .find(|node| node.path.to_string() == "relay")
        .expect("the operator");
    let rastok::plan::NodeKind::Operator(operator) = &mut relay.body else {
        panic!("the stateful Operator")
    };
    let vars = &mut operator.vars;
    vars[0].init = Some(rastok::value::Value::Struct(vec![(
        String::from("field"),
        rastok::value::Value::Int(7),
    )]));
    assert_eq!(
        ValidatedExecutionPlan::try_new(plan).unwrap_err(),
        PlanValidationError::UnrepresentableConstant
    );
}

// ===== round seven, phase one — laziness, name-keyed structs =====

#[test]
fn data_materializes_only_on_demand() {
    // An expression that never reads `data` must never force an
    // opaque payload to decode: a `true` guard, a state write, and
    // an identity emission all leave Avro bytes untouched.
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Encoding};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;

    let run = |source: &str| {
        let compilation = compile(
            &[source],
            &ContractCatalog::try_m0().expect("the standard catalogue holds"),
        )
        .expect("a valid plan");
        let mut journal = MemJournal::new(GraphVersion(1));
        let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
        execution.enable_envelope_views();
        execution
            .accept_input(
                &mut journal,
                IngressProposal {
                    provenance: IngressProvenance::single(
                        rastok::node::Path::new(["probe"]).unwrap(),
                    ),
                    draft: EnvelopeDraft {
                        port: rastok::node::Port::new("in").unwrap(),
                        data: Data::encoded(Encoding::ArrowIpc, *b"\x01\x02"),
                        ext: opaque_ext(),
                    },
                    sequence: IngressSequence::Next,
                    session: None,
                },
            )
            .expect("the injection lands");
        let result = execution.run_ready(&mut journal);
        (
            result,
            execution.outputs().to_vec(),
            execution
                .envelope_views()
                .iter()
                .filter(|event| event.node.is_some() && event.port.name() == "err")
                .count(),
        )
    };
    // A guard reading nothing + identity: bytes, encoding, and MIME
    // survive whole.
    let (result, outputs, errors) = run(
        "graph g : App {\n  input in: variant\n  operator o {\n    on in where true { out = . }\n  }\n  in -> o -> out\n}\n",
    );
    result.expect("no opaque read was asked for");
    assert_eq!(errors, 0, "no opaque read was asked for");
    assert!(matches!(
        outputs[0].envelope.data(),
        Data::Encoded {
            encoding: Encoding::ArrowIpc,
            ..
        }
    ));
    assert_eq!(
        outputs[0].envelope.meta().ext().get("content_type"),
        Some(&rastok::envelope::MetaValue::Scalar(
            rastok::envelope::Scalar::String(String::from("application/vnd.apache.arrow.stream"))
        ))
    );
    // A false guard consumes without decoding and without error.
    let (result, outputs, errors) = run(
        "graph g : App {\n  input in: variant\n  operator o {\n    on in where false { out = . }\n  }\n  in -> o -> out\n}\n",
    );
    result.expect("the false branch performs no read");
    assert_eq!((outputs.len(), errors), (0, 0));
    // A meta-only guard touches meta, never data.
    let (result, outputs, errors) = run(
        "graph g : App {\n  input in: variant\n  operator o {\n    on in where meta.sys.graph_version == 1 { out = . }\n  }\n  in -> o -> out\n}\n",
    );
    result.expect("the meta-only branch performs no data read");
    assert_eq!(errors, 0);
    assert_eq!(outputs.len(), 1);
    // A state write independent of data materializes nothing.
    let (result, outputs, errors) = run(
        "graph g : App {\n  input in: variant\n  operator o {\n    var seen : int = 0\n    on in {\n      seen = seen + 1\n      out = .\n    }\n  }\n  in -> o -> out\n}\n",
    );
    result.expect("the state-only transaction performs no data read");
    assert_eq!(errors, 0);
    assert_eq!(outputs.len(), 1);
}

#[test]
fn short_circuits_never_demand_the_data() {
    // The demand comes from the EVALUATOR, not a pre-scan of the
    // tree: a branch the evaluation never takes must never force an
    // opaque payload to decode, even though `data` appears in it.
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Encoding, Value};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;

    let run = |source: &str| {
        let compilation = compile(
            &[source],
            &ContractCatalog::try_m0().expect("the standard catalogue holds"),
        )
        .expect("a valid plan");
        let mut journal = MemJournal::new(GraphVersion(1));
        let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
        execution.enable_envelope_views();
        execution
            .accept_input(
                &mut journal,
                IngressProposal {
                    provenance: IngressProvenance::single(
                        rastok::node::Path::new(["probe"]).unwrap(),
                    ),
                    draft: EnvelopeDraft {
                        port: rastok::node::Port::new("in").unwrap(),
                        data: Data::encoded(Encoding::ArrowIpc, *b"\x01\x02"),
                        ext: opaque_ext(),
                    },
                    sequence: IngressSequence::Next,
                    session: None,
                },
            )
            .expect("the injection lands");
        let result = execution.run_ready(&mut journal);
        (
            result,
            execution.outputs().to_vec(),
            execution
                .envelope_views()
                .iter()
                .filter(|event| event.node.is_some() && event.port.name() == "err")
                .count(),
        )
    };
    // `false && (data is bool)`: the right side never evaluates —
    // filtered, no decode, no fault.
    let (result, outputs, errors) = run(
        "graph g : App {\n  input in: variant\n  operator o {\n    on in where false && (data is bool) { out = . }\n  }\n  in -> o -> out\n}\n",
    );
    result.expect("the short-circuited right side performs no read");
    assert_eq!((outputs.len(), errors), (0, 0), "filtered without a fault");
    // `true || (data is bool)`: the identity ships the bytes whole.
    let (result, outputs, errors) = run(
        "graph g : App {\n  input in: variant\n  operator o {\n    on in where true || (data is bool) { out = . }\n  }\n  in -> o -> out\n}\n",
    );
    result.expect("the short-circuited right side performs no read");
    assert_eq!(errors, 0, "the right side never ran");
    assert!(matches!(
        outputs[0].envelope.data(),
        Data::Encoded { encoding: Encoding::ArrowIpc, bytes, .. } if bytes.as_ref() == b"\x01\x02"
    ));
    // `false ? size(data) : 1`: the untaken branch never demands.
    let (result, outputs, errors) = run(
        "graph g : App {\n  input in: variant\n  operator o {\n    on in { out = false ? size(data) : 1 }\n  }\n  in -> o -> out\n}\n",
    );
    result.expect("the untaken ternary branch performs no read");
    assert_eq!(errors, 0, "the untaken branch never ran");
    assert_eq!(
        outputs[0].envelope.data(),
        &Data::materialized(Value::Int(1))
    );
    // The control: a taken read is an engine fault. It commits no graph
    // emission and reaches supervision; it is not synthesized on `err`.
    let (result, outputs, errors) = run(
        "graph g : App {\n  input in: variant\n  operator o {\n    on in where true && (data is bool) { out = . }\n  }\n  in -> o -> out\n}\n",
    );
    assert!(
        matches!(
            result,
            Err(rastok::runtime::execution::ExecutionFault::Fault(_))
        ),
        "a real read reaches supervision"
    );
    assert_eq!(
        (outputs.len(), errors),
        (0, 0),
        "the failed transaction emits nothing"
    );
}

#[test]
fn the_carry_is_as_lazy_as_the_name() {
    // Semantics, not spelling: `val copy = data; out = copy` and a
    // taken ternary branch behave exactly like `out = data` — the whole
    // payload ships its REPRESENTATION (bytes, encoding, MIME),
    // opaque or not, however the carry is written.
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Encoding, Namespace};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;

    let run = |body: &str, encoding: Encoding, bytes: &'static [u8]| {
        let source = format!(
            "graph g : App {{\n  input in: variant\n  operator o {{\n    on in {{\n{body}\n    }}\n  }}\n  in -> o -> out\n}}\n"
        );
        let compilation = compile(
            &[source.as_str()],
            &ContractCatalog::try_m0().expect("the standard catalogue holds"),
        )
        .expect("a valid plan");
        let mut journal = MemJournal::new(GraphVersion(1));
        let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
        execution.enable_envelope_views();
        execution
            .accept_input(
                &mut journal,
                IngressProposal {
                    provenance: IngressProvenance::single(
                        rastok::node::Path::new(["probe"]).unwrap(),
                    ),
                    draft: EnvelopeDraft {
                        port: rastok::node::Port::new("in").unwrap(),
                        data: Data::encoded(encoding, bytes.to_vec()),
                        ext: {
                            let mut ext = Namespace::new();
                            ext.insert(
                                String::from("content_type"),
                                rastok::envelope::MetaValue::Scalar(
                                    rastok::envelope::Scalar::String(String::from(
                                        "application/x-opaque",
                                    )),
                                ),
                            );
                            ext
                        },
                    },
                    sequence: IngressSequence::Next,
                    session: None,
                },
            )
            .expect("the injection lands");
        execution
            .run_ready(&mut journal)
            .expect("no forced materialization");
        assert_eq!(
            execution
                .envelope_views()
                .iter()
                .filter(|event| event.node.is_some() && event.port.name() == "err")
                .count(),
            0,
            "no decode was demanded"
        );
        execution.outputs()[0].envelope.clone()
    };
    let holds = |body: &str| {
        let output = run(body, Encoding::ArrowIpc, b"\x01\x02");
        assert!(
            matches!(
                output.data(),
                Data::Encoded { encoding: Encoding::ArrowIpc, bytes, .. } if bytes.as_ref() == b"\x01\x02"
            ),
            "`{body}` must ship the representation: {:?}",
            output.data()
        );
        assert_eq!(
            output.meta().ext().get("content_type"),
            Some(&rastok::envelope::MetaValue::Scalar(
                rastok::envelope::Scalar::String(String::from("application/x-opaque"))
            )),
            "`{body}` must keep the content type"
        );
    };
    holds("      out = data");
    holds("      val copy = data\n      out = copy");
    holds("      out = true ? data : 1");
    holds("      val copy = true ? data : data\n      out = copy");
}

#[test]
fn a_field_access_materializes_exactly_once_per_envelope() {
    // The envelope's own cell is the cache provenance: the first
    // structural access fills it; every later demand — this
    // transaction's or a later node's — reads the cell.
    use rastok::envelope::{Data, Encoding};
    use rastok::runtime::DataSlot;

    let data = Data::encoded(Encoding::Raw, *b"seven");
    assert!(data.materialized_value().is_none(), "nothing read yet");
    let slot = DataSlot::new(&data);
    let first = slot.materialize().expect("raw decodes");
    let second = slot.materialize().expect("the cache answers");
    assert_eq!(first, second);
    assert!(
        data.materialized_value().is_some(),
        "the decode landed in the ENVELOPE's cell, not a side cache"
    );
}

#[test]
fn an_inspection_then_identity_ships_the_filled_cell() {
    // A node inspects `data`, then re-emits the envelope whole: the
    // emitted data carries the FILLED cell, so the next node's
    // demand is a cache read — once per envelope, not once per
    // transaction.
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Encoding, Namespace};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;

    let source = "graph g : App {\n  input in: variant\n  operator o {\n    on in where size(data) > 0 { out = . }\n  }\n  in -> o -> out\n}\n";
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
    execution
        .accept_input(
            &mut journal,
            IngressProposal {
                provenance: IngressProvenance::single(rastok::node::Path::new(["probe"]).unwrap()),
                draft: EnvelopeDraft {
                    port: rastok::node::Port::new("in").unwrap(),
                    data: Data::encoded(Encoding::Raw, *b"ok"),
                    ext: Namespace::new(),
                },
                sequence: IngressSequence::Next,
                session: None,
            },
        )
        .expect("the injection lands");
    execution
        .run_ready(&mut journal)
        .expect("the drain completes");
    let output = &execution.outputs()[0];
    match output.envelope.data() {
        Data::Encoded { bytes, .. } => {
            assert_eq!(bytes.as_ref(), b"ok", "the bytes ship untouched");
        }
        other => panic!("the representation must survive: {other:?}"),
    }
    assert!(
        output.envelope.data().materialized_value().is_some(),
        "the guard's decode rides the emitted envelope"
    );
}

#[test]
fn struct_equality_is_by_name_like_the_seal() {
    use rastok::envelope::Value;
    let left = Value::Struct(vec![
        (String::from("a"), Value::Int(1)),
        (String::from("b"), Value::Int(2)),
    ]);
    let right = Value::Struct(vec![
        (String::from("b"), Value::Int(2)),
        (String::from("a"), Value::Int(1)),
    ]);
    // One canonical identity, one value — equality agrees with the
    // sorted seal in every judge.
    assert_eq!(left, right, "envelope equality is by name");
    assert_eq!(
        rastok_core::canonical_cbor::encode(&rastok_core::canonical::value(&left)),
        rastok_core::canonical_cbor::encode(&rastok_core::canonical::value(&right)),
        "the canonical bytes already agreed"
    );
    // The Rastok expression operator agrees too.
    let signature = rastok::expr::Signature::new()
        .with("a", rastok::datatype::DataType::Variant)
        .with("b", rastok::datatype::DataType::Variant);
    let tree = rastok::expr::compile("a == b", &signature).expect("a valid expression");
    let mut env = std::collections::BTreeMap::new();
    env.insert(
        String::from("a"),
        rastok::value::Value::Struct(vec![
            (String::from("x"), rastok::value::Value::Int(1)),
            (String::from("y"), rastok::value::Value::Int(2)),
        ])
        .into(),
    );
    env.insert(
        String::from("b"),
        rastok::value::Value::Struct(vec![
            (String::from("y"), rastok::value::Value::Int(2)),
            (String::from("x"), rastok::value::Value::Int(1)),
        ])
        .into(),
    );
    assert_eq!(
        rastok::expr::eval(&tree, &env).expect("the comparison evaluates"),
        rastok::expr::EvalValue::Bool(true),
        "Rastok expression == follows the canonical identity"
    );
}

#[test]
fn a_duplicated_struct_field_refuses_at_the_door() {
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Namespace, Value};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;

    let source = "graph g : App {\n  input in: variant\n  operator o {\n    on in { out = . }\n  }\n  in -> o -> out\n}\n";
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
    let error = execution
        .accept_input(
            &mut journal,
            IngressProposal {
                provenance: IngressProvenance::single(rastok::node::Path::new(["probe"]).unwrap()),
                draft: EnvelopeDraft {
                    port: rastok::node::Port::new("in").unwrap(),
                    data: Data::materialized(Value::Struct(vec![
                        (String::from("twin"), Value::Int(1)),
                        (String::from("twin"), Value::Int(2)),
                    ])),
                    ext: Namespace::new(),
                },
                sequence: IngressSequence::Next,
                session: None,
            },
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("one field appears twice"),
        "typed, never first-found: {error}"
    );
    assert!(
        !error.to_string().contains("twin"),
        "runtime field names are not formatted before policy: {error}"
    );
    assert_eq!(journal.records().len(), 0, "refused before the append");
}

#[test]
fn the_conformance_judgement_is_matchable() {
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Namespace, Value};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::{Execution, ExecutionFault};
    use rastok_core::runtime::{ConformanceReason, ValueKind};

    let source = "graph g : App {\n  input alpha : int\n\n  operator o {\n    on a { out = data }\n  }\n  alpha -> o.a\n  o -> out\n}\n";
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
    let submission = |data: Value| IngressProposal {
        provenance: IngressProvenance::single(rastok::node::Path::new(["probe"]).unwrap()),
        draft: EnvelopeDraft {
            port: rastok::node::Port::new("alpha").unwrap(),
            data: Data::materialized(data),
            ext: Namespace::new(),
        },
        sequence: IngressSequence::Next,
        session: None,
    };
    // A tool MATCHES the judgement — no message parsing.
    let error = execution
        .accept_input(
            &mut journal,
            submission(Value::String(String::from("wrong"))),
        )
        .unwrap_err();
    assert!(matches!(
        error,
        ExecutionFault::IngressPinViolation { violation, .. }
            if violation.expected == rastok::datatype::DataType::INT
                && violation.found == ValueKind::String
                && violation.reason == ConformanceReason::TypeMismatch
    ));
    let error = execution
        .accept_input(&mut journal, submission(Value::Int(1 << 40)))
        .unwrap_err();
    assert!(matches!(
        error,
        ExecutionFault::IngressPinViolation { violation, .. }
            if matches!(
                violation.reason,
                ConformanceReason::SignedIntegerOutOfRange { value, bits: 32 }
                    if value == 1 << 40
            )
    ));
}
