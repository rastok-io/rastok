//! Public M1.4 instance scenarios. These proofs enter through source, the
//! checker, lowering, and the Lab; no test reaches into Execution state cells.
#![allow(clippy::disallowed_types, clippy::disallowed_methods)]
#![allow(clippy::expect_used, clippy::panic)]

use rastok::canonical_cbor::{Value as Cbor, decode, encode};
use rastok::compiler::compile;
use rastok::connector::contract::ContractCatalog;
use rastok::golden::{Trace, project};
use rastok::journal::Record;
use rastok::node;
use rastok::plan::GraphVersion;
use std::collections::BTreeMap;
use std::num::NonZeroU32;

const INSTANCE_LAB: &str = r#"
graph instances : App {
  input counted: struct { tenant: string, user: int }
  input persistent: string
  input idle: string
  input fixed: string
  input one_shot: string
  input window: string
  input cascade: string

  output count: int
  output persistent_started: string
  output idle_stopped: string
  output fixed_stopped: string
  output one_shot_started: string
  output one_shot_stopped: string
  output window_started: string
  output window_stopped: string
  output cascade_stopped: string

  graph sessions {
    input in: struct { tenant: string, user: int }
    output out: int
    instance = { key = data.tenant }
    lifetime = { kind = persistent }

    operator counter {
      input in: struct { tenant: string, user: int }
      output out: int
      instance = { key = data.user }
      lifetime = { kind = persistent }
      var visits: int = 0
      on in { visits = visits + 1 ; out = visits }
    }
    in -> counter -> out
  }

  operator keep {
    input in: string
    output started: string
    on start { started = "persistent" }
    on in { }
  }

  operator idle_scope {
    input in: string
    output stopped: string
    lifetime = { kind = idle ; max = duration("1s") }
    on in { }
    on stop { stopped = "idle" }
  }

  operator fixed_scope {
    input in: string
    output stopped: string
    lifetime = { kind = age ; max = duration("1s") }
    on in { }
    on stop { stopped = "fixed" }
  }

  operator one {
    input in: string
    output started: string
    output stopped: string
    lifetime = { kind = once }
    on start { started = "one" }
    on in { }
    on stop { stopped = "one" }
  }

  operator boxes {
    input in: string
    output started: string
    output stopped: string
    lifetime = { kind = slot ; max = duration("1s") }
    on start { started = "window" }
    on in { }
    on stop { stopped = "window" }
  }

  graph closing_parent {
    input in: string
    output stopped: string
    lifetime = { kind = age ; max = duration("1s") }

    operator child {
      input in: string
      output stopped: string
      on in { }
      on stop { stopped = "child" }
    }
    in -> child
    child.stopped -> stopped
  }

  counted -> sessions.in
  sessions.out -> count
  persistent -> keep.in
  keep.started -> persistent_started
  idle -> idle_scope.in
  idle_scope.stopped -> idle_stopped
  fixed -> fixed_scope.in
  fixed_scope.stopped -> fixed_stopped
  one_shot -> one.in
  one.started -> one_shot_started
  one.stopped -> one_shot_stopped
  window -> boxes.in
  boxes.started -> window_started
  boxes.stopped -> window_stopped
  cascade -> closing_parent.in
  closing_parent.stopped -> cascade_stopped
}

lab instances {
  simulation lifecycle {
    scenario key_isolation {
      app.counted = { tenant = "acme" ; user = 7 }
      expect app.count where data == 1
      app.counted = { user = 8 ; tenant = "acme" }
      expect app.count where data == 1
      app.counted = { user = 7 ; tenant = "acme" }
      expect app.count where data == 2
    }

    scenario persistent_starts_once {
      app.persistent = "a"
      expect app.persistent_started
      app.persistent = "b"
      expect app.persistent_started == nothing
    }

    scenario idle_closes_after_silence {
      app.idle = "a"
      expect app.idle_stopped == nothing
      advance duration("1s")
      expect app.idle_stopped where data == "idle"
    }

    scenario fixed_closes_from_start {
      app.fixed = "a"
      advance duration("1s")
      expect app.fixed_stopped where data == "fixed"
    }

    scenario single_pass_gets_a_fresh_generation {
      app.one_shot = "a"
      expect app.one_shot_started
      expect app.one_shot_stopped
      app.one_shot = "b"
      expect app.one_shot_started
      expect app.one_shot_stopped
    }

    scenario tumbling_uses_one_generation_per_nonempty_box {
      app.window = "a"
      expect app.window_started
      advance duration("1s")
      expect app.window_stopped
      app.window = "b"
      expect app.window_started
    }

    scenario graph_close_is_inner_first_and_observable {
      app.cascade = "a"
      advance duration("1s")
      expect app.cascade_stopped where data == "child"
    }
  }
}
"#;

const JOIN_LAB: &str = r#"
type JoinExpiry = union { JoinExpired {} }
graph joined : App {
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
    on (left, right) within duration("1s") last 2 {
      out = left.data + right.data
    }
  }
  left -> pair.left
  right -> pair.right
  pair.out -> out
  pair.expired -> expired
}

lab joined {
  simulation correlation {
    scenario one_instance_only {
      app.left = 1
      expect app.out == nothing
      app.right = 2
      expect app.out == nothing
      app.right = 1
      expect app.out where data == 2
    }
    scenario retained_facts_expire_explicitly {
      app.left = 7
      advance duration("1s")
      expect app.expired where data is JoinExpired
    }
  }
}
"#;

#[test]
fn the_public_lab_observes_every_instance_profile_and_key_isolation() {
    let compilation = compile(
        &[INSTANCE_LAB],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("the complete public instance lab checks");
    let runs = rastok::lab::run(&compilation.plan, GraphVersion(1), &compilation.labs[0]);
    assert_eq!(runs.len(), 7);
    for run in &runs {
        assert!(run.report.passed(), "{:#?}", run.report.failures);
    }

    let cascade = runs
        .iter()
        .find(|run| run.report.scenario == "graph_close_is_inner_first_and_observable")
        .expect("the cascade scenario ran");
    let stops: Vec<_> = cascade
        .records
        .iter()
        .filter_map(|record| match record {
            Record::Transaction(transaction)
                if transaction.trigger == node::Trigger::Lifecycle(node::Lifecycle::Stop) =>
            {
                Some(transaction.owner_path.to_string())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        stops,
        ["closing_parent.child", "closing_parent"],
        "the public trace proves inner-first Graph closure"
    );
}

#[test]
fn the_public_lab_observes_join_correlation_and_expiry() {
    let compilation = compile(
        &[JOIN_LAB],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("the public join lab checks");
    let runs = rastok::lab::run(&compilation.plan, GraphVersion(1), &compilation.labs[0]);
    assert_eq!(runs.len(), 2);
    for run in &runs {
        assert!(run.report.passed(), "{:#?}", run.report.failures);
    }

    let correlated = runs
        .iter()
        .find(|run| run.report.scenario == "one_instance_only")
        .expect("the correlation scenario ran");
    let (index, transaction) = correlated
        .records
        .iter()
        .enumerate()
        .find_map(|(index, record)| match record {
            Record::Transaction(transaction) if transaction.join_inputs.len() == 2 => {
                Some((index, transaction))
            }
            _ => None,
        })
        .expect("one join transaction is projected");
    let trace = project(&correlated.records);
    let (tree, used) = decode(
        trace
            .record_bytes(index)
            .expect("the matching projected record exists"),
    )
    .expect("the canonical trace record decodes");
    assert_eq!(used, trace.record_bytes(index).expect("record").len());
    let Cbor::Map(fields) = tree else {
        panic!("a transaction projects as one map")
    };
    assert_eq!(
        fields.get(&21),
        Some(&Cbor::Array(
            transaction
                .join_inputs
                .iter()
                .map(|id| Cbor::Bytes(id.as_bytes().to_vec()))
                .collect()
        )),
        "trace key 21 preserves declared join-port order"
    );
    let expected_address = encode(&Cbor::Array(vec![
        Cbor::Array(vec![Cbor::Text(String::from("pair"))]),
        Cbor::Array(vec![Cbor::Array(vec![
            Cbor::Array(vec![Cbor::Text(String::from("pair"))]),
            Cbor::Uint(1),
            Cbor::Array(vec![
                Cbor::Array(vec![Cbor::Uint(3), Cbor::Uint(1), Cbor::Uint(32)]),
                Cbor::Array(vec![Cbor::Uint(2), Cbor::Uint(1)]),
            ]),
        ])]),
    ]));
    assert_eq!(
        fields.get(&18),
        Some(&Cbor::Array(vec![
            Cbor::Bytes(expected_address),
            Cbor::Uint(0),
        ])),
        "trace key 18 independently pins scope/key segment order and generation"
    );
}

#[test]
fn moving_one_virtual_shard_changes_no_semantic_or_replay_input() {
    let registry = ContractCatalog::try_m0().expect("the standard catalogue holds");
    let before = compile(&[INSTANCE_LAB], &registry).expect("the public instance lab checks");
    let after = compile(&[INSTANCE_LAB], &registry).expect("the same source checks again");
    assert_eq!(
        before.hash, after.hash,
        "physical placement is not a compiler input"
    );

    let run = |compilation: &rastok::compiler::Compilation| {
        rastok::lab::run(&compilation.plan, GraphVersion(1), &compilation.labs[0])
            .into_iter()
            .find(|run| run.report.scenario == "key_isolation")
            .expect("the keyed scenario ran")
    };
    let before_run = run(&before);
    let after_run = run(&after);
    assert!(
        before_run.report.passed(),
        "{:#?}",
        before_run.report.failures
    );
    assert!(
        after_run.report.passed(),
        "{:#?}",
        after_run.report.failures
    );

    let address = before_run
        .records
        .iter()
        .find_map(|record| match record {
            Record::Transaction(transaction)
                if transaction.owner_path.to_string() == "sessions.counter" =>
            {
                Some(transaction.instance.address().clone())
            }
            _ => None,
        })
        .expect("the public trace contains one keyed child instance");
    let shard_count = NonZeroU32::new(4093).expect("the proof uses a fixed non-zero count");
    let shard = address.virtual_shard(shard_count);

    // Placement is deliberately a lookup owned by the future coordinator,
    // outside the compiler, address and journal APIs. Reassign the exact same
    // virtual shard between two physical workers without feeding either fact
    // back into execution.
    let placement_before = BTreeMap::from([(shard, ("host-a", "worker-1"))]);
    let placement_after = BTreeMap::from([(shard, ("host-b", "worker-7"))]);
    assert_ne!(
        placement_before.get(&shard),
        placement_after.get(&shard),
        "the physical owner really moved"
    );
    assert_eq!(
        address.virtual_shard(shard_count),
        shard,
        "Worker count and assignment cannot perturb virtual sharding"
    );

    assert_eq!(
        before_run.records, after_run.records,
        "the journal facts are placement-neutral"
    );
    let before_trace = project(&before_run.records);
    let after_trace = project(&after_run.records);
    assert_eq!(before_trace, after_trace);
    let stored: Vec<Vec<u8>> = (0..before_trace.len())
        .map(|index| {
            before_trace
                .record_bytes(index)
                .expect("every projected record has bytes")
                .to_vec()
        })
        .collect();
    assert_eq!(
        Trace::from_stored(&stored),
        Some(after_trace),
        "the canonical replay input contains no Worker or Host fact"
    );
}

#[test]
fn invalid_and_missing_instance_key_paths_refuse_at_the_source_boundary() {
    let registry = ContractCatalog::try_m0().expect("the standard catalogue holds");
    for (key, expected) in [
        ("data.missing", "no declared member `missing`"),
        ("[data.tenant]", "canonical scalar/enum leaves"),
    ] {
        let source = format!(
            r#"
graph invalid : App {{
  input in: struct {{ tenant: string }}
  output out: struct {{ tenant: string }}
  operator relay {{
    input in: struct {{ tenant: string }}
    output out: struct {{ tenant: string }}
    instance = {{ key = {key} }}
    lifetime = {{ kind = persistent }}
    on in {{ out = . }}
  }}
  in -> relay -> out
}}
"#
        );
        let bag = compile(&[source.as_str()], &registry).expect_err("the invalid key refuses");
        assert!(
            bag.diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.message().contains(expected)),
            "expected `{expected}`, got {:#?}",
            bag.diagnostics()
        );
    }
}

#[test]
fn a_cycle_through_a_nested_graph_refuses_after_composition() {
    let source = r#"
graph cyclic : App {
  input in: int
  output out: int

  operator outer {
    input in: int
    output out: int
    on in { out = data }
  }
  graph nested {
    input in: int
    output out: int
    operator inner {
      input in: int
      output out: int
      on in { out = data }
    }
    in -> inner.in
    inner.out -> out
  }

  in -> outer.in
  outer.out -> nested.in
  nested.out -> outer.in
  outer.out -> out
}
"#;
    let bag = compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect_err("composition must not hide a spatial cycle");
    assert!(
        bag.diagnostics().iter().any(|diagnostic| {
            diagnostic.code().as_str() == "E-GRAPH-CYCLE" && diagnostic.message().contains("DAG")
        }),
        "{bag:?}"
    );
}

#[test]
fn call_join_pairing_uses_every_terminal_case_and_composed_routes() {
    let source = include_str!("fixtures/alpha_0_1_1/R-169-join-http.rkg");
    let nested = source
        .replace(
            "  operator pair {",
            "  graph frames { input in: Item; output out: Item; in -> out }\n  operator pair {",
        )
        .replace(
            "catalog.out -> pair.body",
            "catalog.out -> frames -> pair.body",
        );
    let paired = source.replace(
        "Completed -> pair.exit",
        "Completed | ServerError -> pair.exit",
    );
    for (program, expected) in [(source, 1), (nested.as_str(), 1), (paired.as_str(), 0)] {
        let compiled = compile(&[program], &ContractCatalog::try_m0().unwrap()).unwrap();
        let warnings: Vec<_> = compiled
            .warnings
            .iter()
            .filter(|warning| warning.code().as_str() == "W-JOIN-UNPAIRED")
            .collect();
        assert_eq!(warnings.len(), expected, "{:?}", compiled.warnings);
        if let Some(warning) = warnings.first() {
            assert!(
                warning
                    .message()
                    .contains("1 to `pair.body`, 0 to `pair.exit`")
            );
            assert!(
                warning
                    .fields()
                    .iter()
                    .any(|(key, value)| *key == "case" && value == "ServerError")
            );
        }
    }
}

#[test]
fn only_a_key_and_a_bound_exempt_an_unpaired_call_join() {
    let source = include_str!("fixtures/alpha_0_1_1/R-169-join-keyed-and-bounded.rkg");
    for (keyed, bound, expected) in [
        (true, "within duration(\"30s\")", 0),
        (true, "last 1", 0),
        (false, "within duration(\"30s\")", 1),
        (false, "last 1", 1),
        (true, "", 1),
    ] {
        let source = source.replace("within duration(\"30s\")", bound);
        let source = if keyed {
            source
        } else {
            source.replace(
                "    instance = { key = (meta.sys.parent_id as? string).orValue(meta.sys.id) }\n",
                "",
            )
        };
        let compiled = compile(&[&source], &ContractCatalog::try_m0().unwrap()).unwrap();
        assert_eq!(
            compiled
                .warnings
                .iter()
                .filter(|warning| warning.code().as_str() == "W-JOIN-UNPAIRED")
                .count(),
            expected,
            "keyed={keyed}, bound={bound}: {:?}",
            compiled.warnings
        );
    }
    let process = include_str!("fixtures/alpha_0_1_1/R-169-join-process.rkg");
    let compiled = compile(&[process], &ContractCatalog::try_m0().unwrap()).unwrap();
    let warning = compiled
        .warnings
        .iter()
        .find(|warning| warning.code().as_str() == "W-JOIN-UNPAIRED")
        .unwrap();
    assert!(warning.message().contains("zero or more frames per Call"));
    assert!(
        warning
            .fields()
            .iter()
            .any(|(key, value)| *key == "case" && value == "all")
    );
}

#[test]
fn a_file_read_pairs_its_frame_with_completed_only() {
    let source = r#"
graph app : App {
  input in: string
  output out: bool
  connector read_file : File {
    mode = read
    path = data as string
    max_read = "1KiB"
    timeout = duration("1s")
  }
  operator pair {
    input body: array<byte>
    input exit: FileExit
    output out: bool
    on (body, exit) { out = true }
  }
  in -> read_file
  read_file.out -> pair.body
  read_file.exit -> match { Completed -> pair.exit; _ -> nothing }
  pair -> out
}
"#;
    let compiled = compile(&[source], &ContractCatalog::try_m0().unwrap()).unwrap();
    let [warning] = compiled.warnings.as_slice() else {
        panic!(
            "expected only the catch-all warning: {:?}",
            compiled.warnings
        );
    };
    assert_eq!(warning.code().as_str(), "W-MATCH-CATCHALL");
    assert_eq!(
        warning.message(),
        "`_` on `read_file.exit` also receives `IoFailed`, `OutcomeUnknown`, `TimeoutExpired`; the answer may have been lost while the operation succeeded"
    );
    for (key, expected) in [
        ("source", "read_file.exit"),
        ("case", "IoFailed|OutcomeUnknown|TimeoutExpired"),
    ] {
        assert!(
            warning
                .fields()
                .iter()
                .any(|(k, v)| *k == key && v == expected),
            "{warning:?}"
        );
    }
}
