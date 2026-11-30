//! The plan package's verification contract, per
//! `docs/architecture/plan-package.md`: the round trip preserves the
//! plan, its declared identity, AND its execution — the boundary-value
//! matrix runs on both sides of the trip; the example's package is
//! pinned like a golden; and every refusal is typed — a bumped
//! version, a corrupted body byte, a corrupted declared hash, an
//! out-of-bounds slot, a non-canonical envelope, a truncated package,
//! and foreign bytes.

#![allow(clippy::disallowed_types, clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rastok::canonical_cbor::{Value as Cbor, decode, encode};
use rastok::compiler::compile;
use rastok::connector::contract::ContractCatalog;
use rastok::plan::{self, DecodeError};
use std::path::PathBuf;

fn example() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/echo.rkg")
}

fn packaged_example() -> (
    rastok::plan::ValidatedExecutionPlan,
    rastok::plan::SemanticHash,
    Vec<u8>,
) {
    let source = std::fs::read_to_string(example()).expect("the example reads");
    let compilation = compile(
        &[source.as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let bytes = plan::encode(&compilation.plan, &compilation.hash);
    (compilation.plan, compilation.hash, bytes)
}

fn packaged_loop() -> (
    rastok::plan::ValidatedExecutionPlan,
    rastok::plan::SemanticHash,
    Vec<u8>,
) {
    let source = r#"
graph countdown : App {
  input in: string
  output out: string

  operator relay : Loop {
    input in: string
    output err: union { LoopExpired { last_state: string } }
    output out: string
    Loop.fuel = 3
    on in { out = Loop.state.data }
  }

  in -> relay -> out
  relay.err -> nothing
}
"#;
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("the command-based Operator Loop crosses source lowering");
    assert!(compilation.warnings.is_empty());
    let bytes = plan::encode(&compilation.plan, &compilation.hash);
    (compilation.plan, compilation.hash, bytes)
}

fn packaged_measure_loop() -> (
    rastok::plan::ValidatedExecutionPlan,
    rastok::plan::SemanticHash,
    Vec<u8>,
) {
    let source = r#"
graph countdown : App {
  input in: int
  output out: int
  operator relay : Loop {
    input in: int
    output out: int
    Loop.measure = Loop.state.data
    on in match {
      data <= 0 => out = data
      _ => Loop.next = data - 1
    }
  }
  in -> relay -> out
  }
"#;
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("the checked measure is a valid categorical Loop");
    let bytes = plan::encode(&compilation.plan, &compilation.hash);
    (compilation.plan, compilation.hash, bytes)
}

#[test]
fn the_round_trip_preserves_the_plan_and_its_identity() {
    let (plan, hash, bytes) = packaged_example();
    let (decoded, declared) = plan::decode(&bytes).expect("the package opens");
    assert_eq!(decoded, plan, "structural equality across the trip");
    assert_eq!(declared, hash, "the identity travels intact");
}

#[test]
fn every_emission_form_preserves_its_ordered_meaning_through_the_package() {
    let source = r#"
graph builders : App {
  input in: struct { n: int }
  output copied: struct { n: int }
  output patched: struct { n: int }
  output fresh: struct { n: int }
  output scalar: int
  output quiet: int
  operator build {
    input in: struct { n: int }
    val bump = 2
    on in {
      copied = .
      patched = { data.n = data.n + 1; data.n = data.n + bump; meta.app.mark = "patched" }
      fresh = { n = data.n + bump }
      scalar = data.n + bump
      quiet = nothing
    }
  }
  in -> build
  build.copied -> copied
  build.patched -> patched
  build.fresh -> fresh
  build.scalar -> scalar
  build.quiet -> quiet
}
lab builders {
  simulation construction {
    scenario forms {
      app.in = { n = 5 }
      expect app.copied where data.n == 5
      expect app.patched where data.n == 7 && meta.app.mark == "patched"
      expect app.fresh where data.n == 7
      expect app.scalar where data == 7
      expect app.quiet == nothing
    }
  }
}
"#;
    let compilation = compile(&[source], &ContractCatalog::try_m0().unwrap()).unwrap();
    let bytes = plan::encode(&compilation.plan, &compilation.hash);
    let (decoded, hash) = plan::decode(&bytes).unwrap();
    assert_eq!(decoded, compilation.plan);
    assert_eq!(hash, compilation.hash);
    assert_eq!(plan::encode(&decoded, &hash), bytes);

    let emissions: Vec<_> = decoded.nodes[1].handlers()[0]
        .dispatch
        .steps()
        .filter_map(|step| match step {
            plan::DispatchStep::Emit { value, .. } => Some(value),
            _ => None,
        })
        .collect();
    assert!(matches!(
        emissions.as_slice(),
        [
            plan::EmitValue::Identity,
            plan::EmitValue::Patch(_),
            plan::EmitValue::FreshData(_),
            plan::EmitValue::Data(_),
            plan::EmitValue::Nothing,
        ]
    ));

    let original = rastok::lab::run(
        &compilation.plan,
        plan::GraphVersion(1),
        &compilation.labs[0],
    );
    let restored = rastok::lab::run(&decoded, plan::GraphVersion(1), &compilation.labs[0]);
    assert_eq!(original.len(), 1);
    assert_eq!(restored.len(), 1);
    assert!(
        original[0].report.passed(),
        "{:?}",
        original[0].report.failures
    );
    assert!(
        restored[0].report.passed(),
        "{:?}",
        restored[0].report.failures
    );
    assert_eq!(original[0].records, restored[0].records);
}

#[test]
fn v16_retains_one_operator_loop_without_a_graph_handler_or_command_port() {
    let (compiled, hash, bytes) = packaged_loop();
    let root = compiled.nodes.first().expect("the root owner");
    assert_eq!(root.extensions, [rastok::plan::ExtensionSpec::App]);
    let owner = &compiled.nodes[1];
    let [rastok::plan::ExtensionSpec::Loop(spec)] = owner.extensions.as_slice() else {
        panic!("the Operator carries exactly one Loop specification");
    };
    assert_eq!(
        spec.fuel.as_ref().expect("fuel").resolved,
        rastok::value::Value::Int(3)
    );
    assert!(spec.delay.is_none());
    assert_eq!(spec.entry.name(), "in");
    assert_eq!(
        spec.terminals,
        [
            rastok::node::Port::new("err").unwrap(),
            rastok::node::Port::new("out").unwrap()
        ]
    );
    assert!(compiled.nodes[1].ports.iter().any(|port| {
        port.port.name() == "err"
            && port.direction == rastok::node::PortDirection::Output
            && port.ty.as_ref()
                == Some(
                    &rastok::node::loop_expired_type(rastok::datatype::DataType::String).unwrap(),
                )
    }));
    assert!(compiled.nodes[1].ports.iter().all(|port| !matches!(
        port.port.name(),
        "next" | "Loop.next" | "Loop.again" | "Loop.done"
    )));
    assert_eq!(compiled.handlers().count(), 1);
    assert_eq!(
        compiled.handlers().next().unwrap().0,
        rastok::node::NodeIndex::new(1)
    );

    let (decoded, declared) = plan::decode(&bytes).expect("v16 revalidates Loop Registry-free");
    assert_eq!(decoded, compiled);
    assert_eq!(declared, hash);

    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Namespace};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&decoded, GraphVersion(1));
    execution
        .accept_input(
            &mut journal,
            IngressProposal {
                provenance: IngressProvenance::single(rastok::node::Path::new(["probe"]).unwrap()),
                draft: EnvelopeDraft {
                    port: rastok::node::Port::new("in").unwrap(),
                    data: Data::materialized(rastok::value::Value::String(String::from("go"))),
                    ext: Namespace::new(),
                },
                sequence: IngressSequence::Next,
                session: None,
            },
        )
        .expect("the App routes the opening input to the Loop Operator");
    execution
        .run_ready(&mut journal)
        .expect("the terminal output reaches the public App boundary");
    assert_eq!(execution.outputs().len(), 1);
    assert_eq!(
        rastok::runtime::data_value(execution.outputs()[0].envelope.data()).unwrap(),
        rastok::value::Value::String(String::from("go"))
    );

    let registry = rastok::connector::drivers::DriverRegistry::default();
    let mut drivers = rastok::connector::drivers::RuntimeDrivers::prepare(&decoded, &registry)
        .expect("a connector-free Loop needs no Driver");
    execution
        .poll_drivers(&mut journal, &mut drivers)
        .expect("a connector-free boundary pump remains inert");
}

#[test]
fn v16_round_trips_the_checked_loop_proof() {
    let (compiled, hash, bytes) = packaged_measure_loop();
    let (decoded, declared) = plan::decode(&bytes).expect("the proof-bearing package opens");
    assert_eq!(decoded, compiled, "the certificate survives categorically");
    assert_eq!(declared, hash, "the proof-bearing identity travels intact");

    let owner = &decoded.nodes[1];
    let [rastok::plan::ExtensionSpec::Loop(spec)] = owner.extensions.as_slice() else {
        panic!("the Operator carries the Loop Extension");
    };
    assert!(spec.fuel.is_none());
    assert_eq!(
        spec.proof.as_ref().expect("the proof travels").decreases,
        [1]
    );
}

#[test]
fn a_partial_foreign_or_false_loop_spec_never_enters_a_v16_plan() {
    let (_, _, bytes) = packaged_loop();
    let mutate_extension = |body: &mut std::collections::BTreeMap<u64, Cbor>,
                            edit: &dyn Fn(&mut Vec<Cbor>)| {
        let Cbor::Array(owners) = body.get_mut(&12).expect("the owner table") else {
            panic!("owners are an array");
        };
        let Cbor::Map(owner) = &mut owners[1] else {
            panic!("the Operator owner is a map");
        };
        let Cbor::Array(extensions) = owner.get_mut(&6).expect("the Extension table") else {
            panic!("extensions are an array");
        };
        let Cbor::Array(extension) = &mut extensions[0] else {
            panic!("the Loop Extension is tagged");
        };
        edit(extension);
    };

    let partial = reframe_body(&bytes, |body| {
        mutate_extension(body, &|extension| {
            let Cbor::Map(spec) = &mut extension[1] else {
                panic!("the Loop specification is a map");
            };
            spec.remove(&1);
        });
    });
    assert!(matches!(
        plan::decode(&partial).unwrap_err(),
        DecodeError::Invalid(rastok::plan::PlanValidationError::InvalidGraphContract {
            detail: "Loop requires positive fuel or a verified measure",
            ..
        })
    ));

    let foreign = reframe_body(&bytes, |body| {
        mutate_extension(body, &|extension| extension[0] = Cbor::Uint(99));
    });
    assert_eq!(
        plan::decode(&foreign).unwrap_err(),
        DecodeError::Malformed(String::from("Extension specification"))
    );

    let (_, _, measured) = packaged_measure_loop();
    let lying = reframe_body(&measured, |body| {
        mutate_extension(body, &|extension| {
            let Cbor::Map(spec) = &mut extension[1] else {
                panic!("the Loop specification is a map");
            };
            let Cbor::Map(proof) = spec.get_mut(&3).expect("the proof") else {
                panic!("the proof is a map");
            };
            proof.insert(3, Cbor::Array(vec![Cbor::Uint(2)]));
        });
    });
    assert!(matches!(
        plan::decode(&lying).unwrap_err(),
        DecodeError::Invalid(rastok::plan::PlanValidationError::InvalidLoopControl {
            detail: "the Loop proof certificate disagrees with the shipped handlers",
            ..
        })
    ));
}

#[test]
fn v16_round_trips_tagged_structural_and_narrowing_expressions() {
    let sources = [
        r#"
type Failure = union { Broken { message: string } }
graph g : App {
  input in: variant
  operator o {
    output failure: Failure
    on in { failure = Broken { message = "no" } }
  }
  in -> o
  o.failure -> nothing
}
"#,
        r#"
type Customer = struct { id: int }
graph g : App {
  input in: variant
  output out: variant
  operator o { on in where data is Customer { out = data.id } }
  in -> o -> out
}
"#,
        r#"
graph g : App {
  input in: int
  output out: int | string
  operator o {
    input in: int
    output out: int | string
    on in { out = 5 }
  }
  in -> o -> out
}
"#,
    ];
    for source in sources {
        let compilation = compile(
            &[source],
            &ContractCatalog::try_m0().expect("the standard catalogue holds"),
        )
        .expect("a valid v16 program");
        let bytes = plan::encode(&compilation.plan, &compilation.hash);
        let (decoded, hash) = plan::decode(&bytes).expect("the current package opens");
        assert_eq!(decoded, compilation.plan);
        assert_eq!(hash, compilation.hash);
    }
}

#[test]
fn v16_round_trips_the_categorical_instance_contract() {
    let source = r#"
graph g : App {
  input in: string
  output out: string
  operator relay {
    instance = { key = data }
    lifetime = { kind = idle ; max = duration("30s") }
    input in: string
    output out: string
    var visits: int = 0
    on start { visits = visits + 1 }
    on in { out = . }
    on stop { visits = visits + 1 }
  }
  in -> relay -> out
}
"#;
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("the keyed program checks");
    let before = compilation
        .plan
        .plan()
        .node_instance(rastok::node::NodeIndex::new(1))
        .expect("the lowered node has an owner");
    assert_eq!(
        before.key.as_ref().expect("the node is keyed").ty,
        rastok::datatype::DataType::String
    );
    assert!(matches!(
        before.lifetime,
        rastok::instance::Lifetime::Idle(30_000_000_000)
    ));
    assert!(compilation.plan.plan().handlers().any(|(_, handler)| {
        handler.activation
            == rastok::node::HandlerActivation::Lifecycle(rastok::node::Lifecycle::Start)
    }));

    let bytes = plan::encode(&compilation.plan, &compilation.hash);
    let (decoded, hash) = plan::decode(&bytes).expect("the v15 package opens");
    assert_eq!(decoded, compilation.plan);
    assert_eq!(hash, compilation.hash);
}

#[test]
fn a_nested_keyed_graph_crosses_the_whole_public_compiler_path() {
    let source = r#"
graph g : App {
  input in: string
  output out: string
  val prefix = "hello "

  graph sessions {
    input in: string
    output out: string
    instance = { key = data }
    lifetime = { kind = persistent }

    operator greet {
      input in: string
      output out: string
      on in { out = prefix + data }
    }

    in -> greet -> out
  }

  in -> sessions -> out
}
"#;
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("the nested keyed graph checks");
    let bytes = plan::encode(&compilation.plan, &compilation.hash);
    let (decoded, hash) = plan::decode(&bytes).expect("the nested package opens");
    assert_eq!(decoded, compilation.plan);
    assert_eq!(hash, compilation.hash);

    let plan = decoded.plan();
    assert!(
        plan.nodes
            .iter()
            .any(|owner| owner.path.to_string() == "sessions")
    );
    assert!(
        plan.nodes
            .iter()
            .any(|node| node.path.to_string() == "sessions.greet")
    );
    assert_eq!(
        plan.edges().len(),
        2,
        "the two composite seams flatten away"
    );
    assert!(
        plan.edges()
            .iter()
            .all(|edge| plan.nodes[edge.owner.index()].path.is_root())
    );
}

#[test]
fn v16_round_trips_a_bounded_join_activation_without_a_second_key_authority() {
    let source = r#"
type JoinExpiry = union { JoinExpired {} }
graph g : App {
  input left: int
  input right: int
  output out: int
  output expired: JoinExpiry
  operator pair {
    instance = { key = data }
    lifetime = { kind = persistent }
    input left: int
    input right: int
    output out: int
    output expired: JoinExpiry
    on (left, right) where left.data == right.data within duration("2s") last 3 {
      out = left.data
    }
  }
  left -> pair.left
  right -> pair.right
  pair.out -> out
  pair.expired -> expired
}
"#;
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("the public bounded join checks");
    let bytes = plan::encode(&compilation.plan, &compilation.hash);
    let (decoded, hash) = plan::decode(&bytes).expect("the bounded join package opens");
    assert_eq!(decoded, compilation.plan);
    assert_eq!(hash, compilation.hash);
    assert!(matches!(
        &decoded.plan().nodes[1].handlers()[0].activation,
        rastok::node::HandlerActivation::Join {
            ports,
            within_ns: Some(2_000_000_000),
            last: Some(3),
        } if ports.iter().map(|port| port.name()).collect::<Vec<_>>() == ["left", "right"]
    ));
}

#[test]
fn the_example_package_matches_its_golden() {
    // Package and trace movements are separately inventoried before the
    // single approval in docs/architecture/lifecycle-registry-identity.md.
    let (_, _, bytes) = packaged_example();
    let rendered: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/echo.rkp");
    if std::env::var("RASTOK_SAVE_GOLDENS").is_ok() {
        std::fs::write(&path, format!("{rendered}\n")).expect("a writable golden dir");
        return;
    }
    let golden = std::fs::read_to_string(&path)
        .expect("no package golden; run once with RASTOK_SAVE_GOLDENS=1 to save");
    assert_eq!(golden.trim(), rendered, "the packaged bytes are pinned");
}

/// Re-frames a package after editing its envelope — the mutation helper
/// the refusal tests share.
fn reframe(bytes: &[u8], edit: impl FnOnce(&mut std::collections::BTreeMap<u64, Cbor>)) -> Vec<u8> {
    let rest = bytes.strip_prefix(b"RKPB").expect("the magic");
    let (envelope, _) = decode(rest).expect("the envelope decodes");
    let Cbor::Map(mut pairs) = envelope else {
        panic!("the envelope is a map");
    };
    edit(&mut pairs);
    let mut out = b"RKPB".to_vec();
    out.extend_from_slice(&encode(&Cbor::Map(pairs)));
    out
}

/// Re-seals a package after deliberately forging its categorical body.
fn reframe_body(
    bytes: &[u8],
    edit: impl FnOnce(&mut std::collections::BTreeMap<u64, Cbor>),
) -> Vec<u8> {
    let rest = bytes.strip_prefix(b"RKPB").expect("the magic");
    let (Cbor::Map(mut envelope), _) = decode(rest).expect("the envelope decodes") else {
        panic!("the envelope is a map");
    };
    let Cbor::Bytes(old_body) = envelope.get(&3).expect("the body") else {
        panic!("the body is bytes");
    };
    let (Cbor::Map(mut body), _) = decode(old_body).expect("the body decodes") else {
        panic!("the body is a map");
    };
    edit(&mut body);
    let body = encode(&Cbor::Map(body));
    let Cbor::Bytes(hash) = envelope.get(&2).expect("the semantic hash") else {
        panic!("the semantic hash is bytes");
    };
    let mut checksum = [0_u8; 32];
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"rastok.plan-package\0");
    hasher.update(&plan::FORMAT_VERSION.to_le_bytes());
    hasher.update(hash);
    hasher.update(&body);
    hasher.finalize_xof().fill(&mut checksum);
    envelope.insert(3, Cbor::Bytes(body));
    envelope.insert(4, Cbor::Bytes(checksum.to_vec()));
    let mut out = b"RKPB".to_vec();
    out.extend_from_slice(&encode(&Cbor::Map(envelope)));
    out
}

#[test]
fn the_root_contract_has_one_serialized_authority() {
    let (_, _, bytes) = packaged_example();
    let forged = reframe_body(&bytes, |body| {
        let Cbor::Array(nodes) = &body[&12] else {
            panic!("nodes")
        };
        let Cbor::Map(root) = &nodes[0] else {
            panic!("App Node")
        };
        let ports = root[&3].clone();
        body.insert(2, ports);
    });
    assert_eq!(
        plan::decode(&forged).unwrap_err(),
        DecodeError::NonCanonical("the body is not the canonical encoding of its plan")
    );
}

#[test]
fn a_connector_cannot_acquire_a_dsl_handler_from_a_raw_plan() {
    let (_, _, bytes) = packaged_example();
    let forged = reframe_body(&bytes, |body| {
        let Cbor::Array(nodes) = body.get_mut(&12).unwrap() else {
            panic!("nodes")
        };
        let Cbor::Map(operator) = &nodes[1] else {
            panic!("Operator")
        };
        let Cbor::Array(operator_body) = &operator[&7] else {
            panic!("Operator body")
        };
        let handlers = operator_body[2].clone();
        let Cbor::Map(connector) = &mut nodes[2] else {
            panic!("Connector")
        };
        let Cbor::Array(connector_body) = connector.get_mut(&7).unwrap() else {
            panic!("Connector body")
        };
        connector_body.push(handlers);
    });
    assert_eq!(
        plan::decode(&forged).unwrap_err(),
        DecodeError::Malformed("Node body".into())
    );
}

#[test]
fn a_node_parent_is_bounds_checked_before_any_signature_is_derived() {
    let (_, _, bytes) = packaged_example();
    let forged = reframe_body(&bytes, |body| {
        let Cbor::Array(nodes) = body.get_mut(&12).unwrap() else {
            panic!("nodes")
        };
        let Cbor::Map(operator) = &mut nodes[1] else {
            panic!("Operator")
        };
        operator.insert(2, Cbor::Uint(u64::from(u32::MAX)));
    });
    assert_eq!(
        plan::decode(&forged).unwrap_err(),
        DecodeError::Invalid(plan::PlanValidationError::InvalidOwnerTree {
            owner: rastok::node::NodeIndex::new(1),
        })
    );
}

#[test]
fn a_connector_cannot_acquire_dsl_state_from_a_package() {
    let source = r#"
graph state : App {
  operator relay {
    var seen: int = 0
    on in { seen = seen + 1 ; out = data }
  }
  connector shell : Process { mode = job ; behavior = deterministic ; command = "cat" ; codec = lines }
  in -> relay -> shell -> out
  shell.err -> nothing
  shell.exit -> nothing
}
"#;
    let compilation = compile(&[source], &ContractCatalog::try_m0().unwrap()).unwrap();
    let bytes = plan::encode(&compilation.plan, &compilation.hash);
    let forged = reframe_body(&bytes, |body| {
        let Cbor::Array(nodes) = body.get_mut(&12).unwrap() else {
            panic!("node array")
        };
        let Cbor::Map(operator) = &nodes[1] else {
            panic!("Operator map")
        };
        let Cbor::Array(operator_body) = &operator[&7] else {
            panic!("Operator body")
        };
        let vars = operator_body[1].clone();
        let Cbor::Map(connector) = &mut nodes[2] else {
            panic!("Connector map")
        };
        let Cbor::Array(connector_body) = connector.get_mut(&7).unwrap() else {
            panic!("Connector body")
        };
        connector_body.push(vars);
    });
    assert_eq!(
        plan::decode(&forged).unwrap_err(),
        DecodeError::Malformed("Node body".into())
    );
}

#[test]
fn serialized_handler_order_cannot_be_normalized_by_containment() {
    let source = r#"
graph order : App {
  input in: string
  operator relay {
    input a: string
    input b: string
    on a { out = data }
    on b { out = data }
  }
  in -> { relay.a ; relay.b }
  relay -> out
}
"#;
    let compilation = compile(&[source], &ContractCatalog::try_m0().unwrap()).unwrap();
    let bytes = plan::encode(&compilation.plan, &compilation.hash);
    let forged = reframe_body(&bytes, |body| {
        let Cbor::Array(nodes) = body.get_mut(&12).unwrap() else {
            panic!("nodes")
        };
        let Cbor::Map(operator) = &mut nodes[1] else {
            panic!("Operator")
        };
        let Cbor::Array(operator_body) = operator.get_mut(&7).unwrap() else {
            panic!("Operator body")
        };
        let Cbor::Array(handlers) = &mut operator_body[2] else {
            panic!("handlers")
        };
        handlers.swap(0, 1);
    });
    assert_eq!(
        plan::decode(&forged).unwrap_err(),
        DecodeError::Invalid(plan::PlanValidationError::NonCanonicalOrder {
            collection: "handlers"
        })
    );
}

fn connector_spec_mut(body: &mut std::collections::BTreeMap<u64, Cbor>) -> &mut Cbor {
    let Cbor::Array(nodes) = body.get_mut(&12).expect("the Node table") else {
        panic!("nodes")
    };
    let Cbor::Map(shell) = &mut nodes[2] else {
        panic!("shell Node")
    };
    let Cbor::Array(kind) = shell.get_mut(&7).expect("Node body") else {
        panic!("Connector body")
    };
    &mut kind[1]
}

#[test]
fn connector_identity_roles_and_exchange_are_categorical_plan_facts() {
    let (_, _, bytes) = packaged_example();

    let forged_id = reframe_body(&bytes, |body| {
        let Cbor::Map(spec) = connector_spec_mut(body) else {
            panic!("the connector spec is a map");
        };
        spec.insert(1, Cbor::Text(String::from("Process")));
    });
    assert_eq!(
        plan::decode(&forged_id).unwrap_err(),
        DecodeError::Malformed(String::from(
            "invalid connector id: expected exactly `<namespace>/<name>@<major>`"
        ))
    );

    let forged_role = reframe_body(&bytes, |body| {
        let Cbor::Map(spec) = connector_spec_mut(body) else {
            panic!("the connector spec is a map");
        };
        spec.insert(4, Cbor::Uint(1));
    });
    assert_eq!(
        plan::decode(&forged_role).unwrap_err(),
        DecodeError::Invalid(rastok::plan::PlanValidationError::ContractRoleMismatch {
            node: rastok::node::OwnerPath::new(["shell"]).unwrap(),
        })
    );

    let forged_exchange = reframe_body(&bytes, |body| {
        let Cbor::Map(spec) = connector_spec_mut(body) else {
            panic!("the connector spec is a map");
        };
        spec.insert(5, Cbor::Uint(3));
    });
    assert_eq!(
        plan::decode(&forged_exchange).unwrap_err(),
        DecodeError::Invalid(
            rastok::plan::PlanValidationError::ContractExchangeMismatch {
                node: rastok::node::OwnerPath::new(["shell"]).unwrap(),
            }
        )
    );
}

#[test]
fn the_process_contract_and_mode_cannot_be_forged_in_a_current_package() {
    use rastok::plan::PlanValidationError;
    let (_, _, bytes) = packaged_example();
    for id in ["std/process@4", "std/process@5", "std/process@99"] {
        let forged = reframe_body(&bytes, |body| {
            let Cbor::Map(spec) = connector_spec_mut(body) else {
                panic!("the connector spec is a map");
            };
            spec.insert(1, Cbor::Text(id.into()));
        });
        assert!(matches!(plan::decode(&forged), Err(DecodeError::Invalid(
            PlanValidationError::UnknownStandardContract { contract, .. }
        )) if contract.as_str() == id));
    }
    for mode in [Some("service"), Some("unknown"), None] {
        let forged = reframe_body(&bytes, |body| {
            let Cbor::Map(spec) = connector_spec_mut(body) else {
                panic!("the connector spec is a map");
            };
            let Cbor::Array(attributes) = spec.get_mut(&3).unwrap() else {
                panic!("attributes");
            };
            if let Some(mode) = mode {
                let Cbor::Array(pair) = attributes.iter_mut().find(|item| {
                    matches!(item, Cbor::Array(pair) if pair[0] == Cbor::Text("mode".into()))
                }).unwrap() else { panic!("attribute pair"); };
                pair[1] = Cbor::Array(vec![Cbor::Uint(1), Cbor::Text(mode.into())]);
            } else {
                attributes.retain(|item| {
                    !matches!(item,
                        Cbor::Array(pair) if pair[0] == Cbor::Text("mode".into())
                    )
                });
            }
        });
        let expected = match mode {
            Some("service") => PlanValidationError::ContractRoleMismatch {
                node: rastok::node::OwnerPath::new(["shell"]).unwrap(),
            },
            Some(_) => PlanValidationError::ContractAttributeMismatch {
                node: rastok::node::OwnerPath::new(["shell"]).unwrap(),
                attribute: "mode".into(),
            },
            None => PlanValidationError::MissingContractAttribute {
                node: rastok::node::OwnerPath::new(["shell"]).unwrap(),
                attribute: "mode",
            },
        };
        assert_eq!(plan::decode(&forged), Err(DecodeError::Invalid(expected)));
    }
}

#[test]
fn every_refusal_is_typed() {
    let (_, _, bytes) = packaged_example();

    // Foreign bytes.
    let mut foreign = bytes.clone();
    foreign[0] = b'X';
    assert_eq!(plan::decode(&foreign).unwrap_err(), DecodeError::BadMagic);

    // A future format version — refused by name.
    let future = u64::from(plan::FORMAT_VERSION) + 1;
    let bumped = reframe(&bytes, |pairs| {
        pairs.insert(1, Cbor::Uint(future));
    });
    assert_eq!(
        plan::decode(&bumped).unwrap_err(),
        DecodeError::UnsupportedVersion(future)
    );

    // A different version is refused, never interpreted under this registry.
    for draft in 0..u64::from(plan::FORMAT_VERSION) {
        let unsupported = reframe(&bytes, |pairs| {
            pairs.insert(1, Cbor::Uint(draft));
        });
        assert_eq!(
            plan::decode(&unsupported).unwrap_err(),
            DecodeError::UnsupportedVersion(draft)
        );
    }

    // A version beyond u32 is reported AS READ — never saturated
    // into a number that was not in the bytes.
    let huge = reframe(&bytes, |pairs| {
        pairs.insert(1, Cbor::Uint(u64::MAX));
    });
    assert_eq!(
        plan::decode(&huge).unwrap_err(),
        DecodeError::UnsupportedVersion(u64::MAX)
    );

    // A corrupted DECLARED HASH — the checksum covers the whole
    // association, not the body alone (the v1 hole: this byte flip
    // was accepted).
    let lying = reframe(&bytes, |pairs| {
        let Some(Cbor::Bytes(hash)) = pairs.get_mut(&2) else {
            panic!("the hash is bytes");
        };
        hash[0] ^= 0x01;
    });
    assert_eq!(
        plan::decode(&lying).unwrap_err(),
        DecodeError::BrokenChecksum
    );

    // One corrupted body byte — the seal catches it before parsing.
    let corrupted = reframe(&bytes, |pairs| {
        let Some(Cbor::Bytes(body)) = pairs.get_mut(&3) else {
            panic!("the body is bytes");
        };
        let middle = body.len() / 2;
        body[middle] ^= 0x01;
    });
    assert_eq!(
        plan::decode(&corrupted).unwrap_err(),
        DecodeError::BrokenChecksum
    );

    // A truncated package — diagnosed as exactly that: the reader's
    // own category says the bytes END EARLY, not that they are
    // foreign.
    let truncated = &bytes[..bytes.len() / 2];
    assert_eq!(
        plan::decode(truncated).unwrap_err(),
        DecodeError::Read(rastok::canonical_cbor::DecodeError::UnexpectedEof)
    );

    // A syntactically foreign head (an indefinite-length map, 0xbf)
    // is a DIFFERENT category from truncation.
    let mut foreign_head = bytes.clone();
    foreign_head[4] = 0xbf;
    assert_eq!(
        plan::decode(&foreign_head).unwrap_err(),
        DecodeError::Read(rastok::canonical_cbor::DecodeError::UnsupportedHead(0xbf))
    );
}

#[test]
fn the_boundary_value_matrix_executes_identically_across_the_trip() {
    // The refuting counter-example first: v1 decoded the long literal
    // as a uint, and the sum stopped evaluating. Then the rest of the
    // integer boundary.
    for literal in [
        "2147483648 + -2147483648",
        "2147483647",
        "2147483648",
        "-2147483648",
        "-2147483649",
        "9223372036854775807",
        "-9223372036854775807",
        "0 - 9223372036854775807",
    ] {
        let source = format!(
            "graph probe : App {{\n  input in: string\n  output out: variant\n  operator o {{\n    on in {{ out = {literal} }}\n  }}\n\n  in -> o -> out\n}}\n"
        );
        let compilation = compile(
            &[source.as_str()],
            &ContractCatalog::try_m0().expect("the standard catalogue holds"),
        )
        .expect("a valid plan");
        let bytes = plan::encode(&compilation.plan, &compilation.hash);
        let (decoded, _) = plan::decode(&bytes).expect("the package opens");
        assert_eq!(
            decoded, compilation.plan,
            "structural equality for `{literal}`"
        );
        let compiled_run = run_boundary_probe(&compilation.plan);
        let decoded_run = run_boundary_probe(&decoded);
        assert_eq!(
            compiled_run, decoded_run,
            "`{literal}` must execute identically across the trip"
        );
        assert_eq!(
            compiled_run.1, 0,
            "`{literal}` is a valid program; the run has no errors"
        );
    }
}

/// One injection through a boundary-only plan; returns the rendered
/// outputs and the error count — the execution fingerprint the matrix
/// compares.
fn run_boundary_probe(plan: &rastok::plan::ValidatedExecutionPlan) -> (Vec<String>, usize) {
    use rastok::connector::exchange::EnvelopeDraft;
    use rastok::connector::exchange::IngressProposal;
    use rastok::connector::exchange::IngressProvenance;
    use rastok::connector::exchange::IngressSequence;
    use rastok::envelope::{Data, Namespace, Value};
    use rastok::journal::MemJournal;
    use rastok::plan::GraphVersion;
    use rastok::runtime::execution::Execution;
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(plan, GraphVersion(1));
    execution.enable_envelope_views();
    let submission = IngressProposal {
        provenance: IngressProvenance::single(rastok::node::Path::new(["probe"]).unwrap()),
        draft: EnvelopeDraft {
            port: rastok::node::Port::new("in").unwrap(),
            data: Data::materialized(Value::String(String::from("go"))),
            ext: Namespace::new(),
        },
        sequence: IngressSequence::Next,
        session: None,
    };
    execution
        .accept_input(&mut journal, submission)
        .expect("the injection lands");
    execution
        .run_ready(&mut journal)
        .expect("the drain completes");
    let outputs = execution
        .outputs()
        .iter()
        .map(|output| format!("{}: {:?}", output.port, output.envelope.data()))
        .collect();
    (
        outputs,
        execution
            .envelope_views()
            .iter()
            .filter(|event| event.node.is_some() && event.port.name() == "err")
            .count(),
    )
}

#[test]
fn an_out_of_bounds_slot_cannot_become_a_validated_plan() {
    let (plan, _, _) = packaged_example();
    // A well-shaped plan naming impossible structure: the machine
    // would index past the node table (the review's NodeIndex(999)). The
    // validity claim does not travel through into_inner — the raw
    // plan must re-earn the type, and cannot.
    let mut raw = plan.into_inner();
    raw.nodes[1].parent = Some(rastok::node::NodeIndex::new(999));
    let refused = rastok::plan::ValidatedExecutionPlan::try_from(raw);
    assert!(
        refused.is_err(),
        "NodeIndex(999) never earns the validated type"
    );
    // And since `plan::encode` only accepts the validated type, the
    // property holds by construction: what encode accepts, decode
    // reads back — there is no way to package the invalid plan.
}

#[test]
fn a_non_canonical_envelope_refuses() {
    let (_, _, bytes) = packaged_example();

    // Reordered header keys: same fields, same checksum coverage,
    // different bytes — not the canonical encoding. Raw splice,
    // because the canonical encoder itself refuses to write an
    // unsorted map: entry (1, uint 2) is bytes 5..7, entry
    // (2, bytes32) is the 35 bytes after it; swap them.
    assert_eq!(
        &bytes[4..7],
        &[0xa4, 0x01, 0x02],
        "the envelope head is stable"
    );
    assert_eq!(&bytes[7..10], &[0x02, 0x58, 0x20], "the hash entry follows");
    let mut reordered = bytes.clone();
    let version_entry: Vec<u8> = bytes[5..7].to_vec();
    let hash_entry: Vec<u8> = bytes[7..42].to_vec();
    reordered.splice(5..42, hash_entry.into_iter().chain(version_entry));
    // The reader itself is strict now: unsorted keys refuse at the
    // parse, in the reader's own non-canonical category.
    assert!(matches!(
        plan::decode(&reordered).unwrap_err(),
        DecodeError::Read(rastok::canonical_cbor::DecodeError::NonCanonical(_))
    ));

    // A non-minimal integer in the header: uint 2 written on two
    // bytes (0x18 0x02) instead of one. The checksum still holds —
    // the VALUE is unchanged — so only the canonicity check refuses.
    assert_eq!(
        &bytes[4..7],
        &[0xa4, 0x01, 0x02],
        "the envelope head is stable"
    );
    let mut widened = bytes.clone();
    widened.splice(6..7, [0x18, 0x02]);
    assert!(matches!(
        plan::decode(&widened).unwrap_err(),
        DecodeError::Read(rastok::canonical_cbor::DecodeError::NonCanonical(_))
    ));

    // All four required fields and the checksum are valid; an extra
    // canonical key must still refuse, even without re-encoding the header.
    let mut extended = bytes;
    extended[4] = 0xa5;
    extended.extend_from_slice(&[5, 0]);
    assert!(matches!(
        plan::decode(&extended),
        Err(DecodeError::NonCanonical(_))
    ));
}

#[test]
fn overflowing_declared_lengths_refuse_without_panic() {
    // A byte string announcing u64::MAX bytes: 0x5b + 8 length
    // bytes. The decoder must refuse arithmetically — LengthOverflow
    // or an early end — never a panicking add.
    let mut byte_bomb = vec![0x5b];
    byte_bomb.extend_from_slice(&u64::MAX.to_be_bytes());
    assert!(matches!(
        decode(&byte_bomb).unwrap_err(),
        rastok::canonical_cbor::DecodeError::LengthOverflow
    ));

    // The same bomb as a text string (0x7b).
    let mut text_bomb = vec![0x7b];
    text_bomb.extend_from_slice(&u64::MAX.to_be_bytes());
    assert!(matches!(
        decode(&text_bomb).unwrap_err(),
        rastok::canonical_cbor::DecodeError::LengthOverflow
    ));

    // A large-but-addressable declared length with no data behind
    // it is truncation, not overflow — the categories stay honest.
    let mut hungry = vec![0x5a];
    hungry.extend_from_slice(&0x1000_0000u32.to_be_bytes());
    assert!(matches!(
        decode(&hungry).unwrap_err(),
        rastok::canonical_cbor::DecodeError::UnexpectedEof
    ));
}

#[test]
fn nesting_beyond_the_budget_refuses_before_the_stack_does() {
    // 512 nested single-element arrays: a legal-looking prefix that
    // would recurse past any reasonable stack — refused by budget,
    // never by overflow.
    let mut deep = vec![0x81u8; 512];
    deep.push(0x00);
    assert_eq!(
        decode(&deep).unwrap_err(),
        rastok::canonical_cbor::DecodeError::NestingLimitExceeded
    );
}

#[test]
fn array_length_hints_cannot_hide_the_first_invalid_child_or_exhaust_the_reader() {
    // The input holds neither the outer nor the inner array's declared items.
    let nested = [0x98, 64, 0x9a, 0xff, 0xff, 0xff, 0xff];
    assert_eq!(
        decode(&nested),
        Err(rastok::canonical_cbor::DecodeError::UnexpectedEof)
    );
    let mut invalid = nested.to_vec();
    invalid.push(0xff);
    assert_eq!(
        decode(&invalid),
        Err(rastok::canonical_cbor::DecodeError::UnsupportedHead(0xff))
    );
}

fn nested_additions(count: usize) -> String {
    let additions = "+ 1 ".repeat(count);
    format!(
        "graph deep : App {{\n  input in: string\n  operator o {{\n    var seen : int = 0\n\n    on in {{\n      \
         seen = 1 {additions}\n      out = data\n    }}\n  }}\n\n  in -> o -> out\n}}\n"
    )
}

#[test]
fn a_program_beyond_the_nesting_budget_refuses_by_name() {
    // The reviewer's counter-example: a source the checker accepts
    // whose plan outgrows the reader's budget. It must die as a NAMED
    // user diagnostic — the budget is a source-level limit — never as
    // an internal-plan error, and never as an encoded package that
    // no decoder reads.
    let source = nested_additions(200);
    let bag = compile(
        &[source.as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("beyond the budget");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.code().as_str() == "E-PLAN-DEPTH"),
        "{bag:?}"
    );
    assert!(
        bag.diagnostics()
            .iter()
            .all(|diagnostic| diagnostic.code().as_str() != "E-INTERNAL-PLAN"),
        "{bag:?}"
    );
}

#[test]
fn a_nan_plan_equals_itself_across_the_trip() {
    // `0.0 / 0.0` is a legal constant NaN. Structural plan equality
    // is canonical-bits equality, so the round trip preserves the
    // claim the header test makes — "structural equality across the
    // trip" — instead of a plan that stops equalling itself.
    let source = "graph g : App {\n  input in: string\n  operator o {\n    var seen : double = 0.0 / 0.0\n\n    on in {\n      out = data\n    }\n  }\n\n  in -> o -> out\n}\n";
    let compilation = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("a valid plan");
    let bytes = plan::encode(&compilation.plan, &compilation.hash);
    let (decoded, _) = plan::decode(&bytes).expect("the package opens");
    assert_eq!(decoded, compilation.plan, "NaN included");
}

#[test]
fn the_zero_signs_are_two_plans() {
    // `+0.0` and `-0.0` have different canonical bytes; two plans
    // differing only there must compare UNEQUAL structurally — the
    // packages differ, so equality may not say otherwise.
    let with_zero = |zero: &str| {
        let source = format!(
            "graph g : App {{\n  input in: string\n  operator o {{\n    var seen : double = {zero}\n\n    on in {{\n      out = data\n    }}\n  }}\n\n  in -> o -> out\n}}\n"
        );
        compile(
            &[source.as_str()],
            &ContractCatalog::try_m0().expect("the standard catalogue holds"),
        )
        .expect("a valid plan")
    };
    let positive = with_zero("0.0");
    let negative = with_zero("-0.0");
    assert_ne!(
        positive.plan, negative.plan,
        "different canonical bytes, different plans"
    );
    assert_ne!(
        plan::encode(&positive.plan, &positive.hash),
        plan::encode(&negative.plan, &negative.hash),
    );
}

#[test]
fn a_hostile_depth_source_refuses_and_the_process_survives() {
    // Re-exec pattern: the deep compiles run in a CHILD process, so a
    // regression (a recursive pass before the gate, a recursive drop
    // of the refused tree) kills the child and fails the assertion —
    // never the harness. The reviewer's counter-example was exactly
    // this: E-PLAN-DEPTH at 200 additions, a dead process at 5 000.
    if std::env::var("RASTOK_DEPTH_PROBE").is_ok() {
        // A left-fold chain: the parser builds it with NO recursion,
        // so only the post-parse gate can catch it — and the refused
        // 30 000-deep tree must be dismantled iteratively.
        let chain = nested_additions(30_000);
        let bag = compile(
            &[chain.as_str()],
            &ContractCatalog::try_m0().expect("the standard catalogue holds"),
        )
        .expect_err("beyond the budget");
        assert!(
            bag.diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.code().as_str() == "E-PLAN-DEPTH"),
            "{bag:?}"
        );
        // A parenthesis tower: pure parser recursion, zero AST depth
        // — the parser's own guard must refuse it.
        let tower = format!(
            "graph g : App {{\n  input in: string\n  operator o {{\n    var seen : int = 0\n\n    on in {{\n      \
             seen = {}1{}\n      out = data\n    }}\n  }}\n\n  in -> o -> out\n}}\n",
            "(".repeat(5_000),
            ")".repeat(5_000),
        );
        let bag = compile(
            &[tower.as_str()],
            &ContractCatalog::try_m0().expect("the standard catalogue holds"),
        )
        .expect_err("beyond the guard");
        assert!(
            bag.diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.code().as_str() == "E-PLAN-DEPTH"),
            "{bag:?}"
        );
        println!("DEPTH_PROBE_SURVIVED");
        return;
    }
    let exe = std::env::current_exe().expect("the test binary");
    let output = std::process::Command::new(exe)
        .args([
            "--exact",
            "a_hostile_depth_source_refuses_and_the_process_survives",
            "--nocapture",
        ])
        .env("RASTOK_DEPTH_PROBE", "1")
        .output()
        .expect("the child spawns");
    assert!(
        output.status.success(),
        "the child died instead of refusing by name:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("DEPTH_PROBE_SURVIVED"));
}

#[test]
fn a_deep_but_budgeted_program_rides_the_round_trip() {
    let source = nested_additions(100);
    let compilation = compile(
        &[source.as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("within the budget");
    let bytes = plan::encode(&compilation.plan, &compilation.hash);
    let (decoded, declared) = plan::decode(&bytes).expect("what encode accepts, decode reads");
    assert_eq!(decoded, compilation.plan);
    assert_eq!(declared, compilation.hash);
}

#[test]
fn the_depth_boundaries_are_exact() {
    // One unit per SYNTACTIC level, so the visible budget is the
    // real one. A parenthesis tower spends parser recursion without
    // creating AST depth: 127 pairs fit under the 128-entry guard
    // (the expression itself is the first entry), the 128th refuses
    // at CHECK with the structured `depth` payload.
    let parens = |n: usize| {
        format!(
            "graph g : App {{\n  input in: string\n  operator o {{\n    var seen : int = 0\n\n    on in {{\n      \
             seen = {}1{}\n      out = data\n    }}\n  }}\n\n  in -> o -> out\n}}\n",
            "(".repeat(n),
            ")".repeat(n),
        )
    };
    compile(
        &[parens(127).as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("127 pairs fit the parser guard");
    let bag = compile(
        &[parens(128).as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("the 128th refuses");
    let depth = bag
        .diagnostics()
        .iter()
        .find(|diagnostic| diagnostic.code().as_str() == "E-PLAN-DEPTH")
        .expect("refused by name");
    assert_eq!(depth.phase(), rastok::diagnostics::Phase::Check);
    assert!(
        depth
            .fields()
            .iter()
            .any(|(name, value)| *name == "depth" && value == "129"),
        "the structured payload, not the sentence: {:?}",
        depth.fields()
    );

    // A flat addition chain reaches the expression budget before the larger
    // reader budget. With the scalar leaf, 127 additions make 128 expression
    // levels. That deepest accepted chain must encode and read back; the next
    // addition refuses at Check, just like the parenthesis tower above.
    let deep_ok = nested_additions(rastok::expr::MAX_EXPRESSION_DEPTH - 1);
    let compilation = compile(
        &[deep_ok.as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("127 additions fit the expression budget");
    let bytes = plan::encode(&compilation.plan, &compilation.hash);
    plan::decode(&bytes).expect("the deepest accepted program reads back");
    let bag = compile(
        &[nested_additions(rastok::expr::MAX_EXPRESSION_DEPTH).as_str()],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("the 128th addition refuses");
    let depth = bag
        .diagnostics()
        .iter()
        .find(|diagnostic| diagnostic.code().as_str() == "E-PLAN-DEPTH")
        .expect("refused by name");
    assert_eq!(depth.phase(), rastok::diagnostics::Phase::Check);
    assert!(
        depth
            .fields()
            .iter()
            .any(|(name, value)| *name == "depth" && value == "129"),
        "{:?}",
        depth.fields()
    );
}

#[test]
fn bounded_source_expressions_still_reach_the_plan_depth_guard() {
    // Like the raw-plan boundary probe, this combined-depth case needs more
    // than the host debug test harness's default 2 MiB thread stack.
    std::thread::Builder::new()
        .name(String::from("source-transport-depth"))
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            let source = |lists: usize| {
                format!(
                    "graph g : App {{\n  input in: string\n  operator o {{\n\
                     var seen: int = 0\n  on in {{\n\
                     seen = size({}1{}) + 1 + 1\n  out = data\n\
                     }}\n  }}\n  in -> o -> out\n}}\n",
                    "[".repeat(lists),
                    "]".repeat(lists),
                )
            };
            let catalog = ContractCatalog::try_m0().expect("the standard catalogue holds");
            let accepted = compile(&[source(119).as_str()], &catalog).expect("level 254 fits");
            assert_eq!(
                plan::decode(&plan::encode(&accepted.plan, &accepted.hash)).unwrap(),
                (accepted.plan, accepted.hash)
            );
            // Expression depth 124 and type depth 121 both fit their 128-level
            // bounds. Only their serialized containment reaches the reader bound.
            let refused = compile(&[source(120).as_str()], &catalog).unwrap_err();
            let depth = refused
                .diagnostics()
                .iter()
                .find(|diagnostic| diagnostic.code().as_str() == "E-PLAN-DEPTH")
                .expect("the serialized-depth guard refuses by name");
            assert_eq!(depth.phase(), rastok::diagnostics::Phase::Plan);
            assert!(
                depth
                    .fields()
                    .iter()
                    .any(|(name, value)| *name == "depth" && value == "256")
            );
            assert!(depth.message().contains("reaches level 256"));
            assert!(depth.message().contains("a level below 256"));
        })
        .expect("the source depth probe starts")
        .join()
        .expect("the source and transport boundaries hold");
}

fn expression_depth_program(output: &str, expression: &str) -> String {
    format!(
        "graph g : App {{\n input in: int\n output out: {output}\n\
         operator o {{\n input in: int\n output out: {output}\n\
         on in {{ out = {expression} }}\n }}\n in -> o -> out\n}}\n"
    )
}

fn assert_resolved_depth_boundary(accepted: String, refused: String) {
    // As in the transport-depth probe, compiling at the boundary needs more
    // stack than the host debug harness provides, without changing any budget.
    std::thread::Builder::new()
        .name(String::from("resolved-expression-depth"))
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let catalog = ContractCatalog::try_m0().unwrap();
            let compiled = compile(&[&accepted], &catalog).expect("resolved depth 128 fits");
            assert_eq!(
                plan::decode(&plan::encode(&compiled.plan, &compiled.hash)).unwrap(),
                (compiled.plan, compiled.hash)
            );
            let bag = compile(&[&refused], &catalog).expect_err("resolved depth 129 refuses");
            let diagnostic = assert_depth_refusal(&bag, rastok::diagnostics::Phase::Check, 129);
            assert!(diagnostic.message().contains("resolved"), "{diagnostic:?}");
            assert!(
                diagnostic.message().contains("conversions"),
                "{diagnostic:?}"
            );
        })
        .unwrap()
        .join()
        .unwrap();
}

fn assert_depth_refusal(
    bag: &rastok::diagnostics::Bag,
    phase: rastok::diagnostics::Phase,
    depth: usize,
) -> &rastok::diagnostics::Diagnostic {
    assert!(
        bag.diagnostics()
            .iter()
            .all(|diagnostic| diagnostic.code().as_str() != "E-INTERNAL-PLAN"),
        "a depth refusal is never a compiler defect: {bag:?}"
    );
    let diagnostic = bag
        .diagnostics()
        .iter()
        .find(|diagnostic| diagnostic.code().as_str() == "E-PLAN-DEPTH")
        .expect("depth refuses by name");
    assert_eq!(diagnostic.phase(), phase, "{bag:?}");
    assert!(
        diagnostic
            .fields()
            .iter()
            .any(|(name, value)| *name == "depth" && value == &depth.to_string()),
        "{diagnostic:?}"
    );
    diagnostic
}

#[test]
fn contextual_union_conversions_spend_the_expression_budget() {
    // A source leaf and 126 additions leave exactly one level for the union.
    let source =
        |additions| expression_depth_program("int?", &format!("data{}", " + 1".repeat(additions)));
    assert_resolved_depth_boundary(source(126), source(127));
}

#[test]
fn typed_constant_conversions_spend_the_expression_budget() {
    // A field of a unit constant is reified with two typed-literal conversions.
    let source = |additions| {
        format!(
            "val constant = {{ field = 1 }}\n{}",
            expression_depth_program(
                "int",
                &format!("constant.field{}", " + 1".repeat(additions))
            )
        )
    };
    assert_resolved_depth_boundary(source(125), source(126));
}

#[test]
fn narrowed_reads_spend_the_expression_budget() {
    let source = |additions| {
        expression_depth_program("int", &format!("data{}", " + 1".repeat(additions)))
            .replace("input in: int", "input in: int?")
            .replace("on in {", "on in where data is int {")
    };
    assert_resolved_depth_boundary(source(126), source(127));
}

#[test]
fn typed_constants_narrowing_and_union_construction_share_one_budget() {
    // Two typed-literal levels, a narrowed read and the destination union
    // compose on the same path. None gets a separate allowance.
    let source = |additions| {
        format!(
            "val constant: int? = 1\n{}",
            expression_depth_program("int?", &format!("constant{}", " + 1".repeat(additions)))
                .replace("on in {", "on in where constant is int {")
        )
    };
    assert_resolved_depth_boundary(source(123), source(124));
}

#[test]
fn nested_optional_constructors_spend_the_expression_budget() {
    let source = |additions| {
        format!(
            "type Inner = struct {{ field: int? }}\n\
             type Outer = struct {{ field: Inner? }}\n{}",
            expression_depth_program(
                "Outer",
                &format!(
                    "{{ field = {{ field = data{} }} }}",
                    " + 1".repeat(additions)
                )
            )
        )
    };
    // Each struct adds a written level and a conversion on its optional field.
    assert_resolved_depth_boundary(source(123), source(124));
}

fn constant_path_depth_program(members: usize, additions: usize) -> String {
    let constant = format!("{}1{}", "{ field = ".repeat(members), " }".repeat(members));
    expression_depth_program(
        "int",
        &format!(
            "constant{}{}",
            ".field".repeat(members),
            " + 1".repeat(additions)
        ),
    )
    .replacen(
        "operator o {",
        &format!("val constant = {constant}\n operator o {{"),
        1,
    )
}

#[test]
fn lowered_constant_paths_spend_the_expression_budget() {
    // A Path is one source node; lowering inserts an Index for the member.
    // A literal map's member type is variant, so the authored cast is required.
    let source = |additions| {
        expression_depth_program(
            "int",
            &format!("(constant.field as int){}", " + 1".repeat(additions)),
        )
        .replacen(
            "operator o {",
            "val constant = { \"field\": 1 }\n operator o {",
            1,
        )
    };
    assert_resolved_depth_boundary(source(125), source(126));
}

#[test]
fn oversized_constant_paths_keep_the_two_depth_refusals_distinct() {
    std::thread::Builder::new()
        .name(String::from("constant-transport-depth"))
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            let catalog = ContractCatalog::try_m0().unwrap();
            for (members, expression_depth) in [(1, 129), (8, 136)] {
                let source = constant_path_depth_program(members, 127);
                let bag = compile(&[&source], &catalog).unwrap_err();
                assert_depth_refusal(&bag, rastok::diagnostics::Phase::Check, expression_depth);
            }
            for (members, serialized_depth) in [(32, 268), (64, 396)] {
                let source = constant_path_depth_program(members, 127);
                let bag = compile(&[&source], &catalog).unwrap_err();
                assert_depth_refusal(&bag, rastok::diagnostics::Phase::Plan, serialized_depth);
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn nested_constructors_keep_the_independent_transport_budget() {
    std::thread::Builder::new()
        .name(String::from("constructor-transport-depth"))
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            let catalog = ContractCatalog::try_m0().unwrap();
            // Measured with these exact sources on 0.1.0-alpha as well: the
            // refusal and its serialized depth must stay unchanged.
            for (constructors, optional, serialized_depth) in [(100, "", 313), (60, "?", 314)] {
                let mut source = String::from("type T0 = int\n");
                for index in 1..=constructors {
                    source.push_str(&format!(
                        "type T{index} = struct {{ field: T{}{optional} }}\n",
                        index - 1,
                    ));
                }
                source.push_str(&expression_depth_program(
                    &format!("T{constructors}"),
                    &format!(
                        "{}1{}",
                        "{ field = ".repeat(constructors),
                        " }".repeat(constructors)
                    ),
                ));
                let bag = compile(&[&source], &catalog).unwrap_err();
                // Expression and type depths fit 128 in both programs. The
                // serialized containment is the only budget that refuses.
                assert_depth_refusal(&bag, rastok::diagnostics::Phase::Plan, serialized_depth);
            }
        })
        .unwrap()
        .join()
        .unwrap();
}
