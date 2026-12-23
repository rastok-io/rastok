//! Real filesystem evidence for the one-file outbound Driver.
//!
//! Filesystem effects belong at this boundary, not in the deterministic core.
#![allow(clippy::disallowed_types, clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rastok::compiler::compile;
use rastok::connector::contract::ContractCatalog;
use rastok::connector::drivers::{DriverRegistry, FileFactory, RuntimeDrivers};
use rastok::connector::exchange::EnvelopeDraft;
use rastok::connector::exchange::IngressProposal;
use rastok::connector::exchange::IngressProvenance;
use rastok::connector::exchange::IngressSequence;
use rastok::envelope::{Data, Namespace, Value};
use rastok::journal::{Journal, MemJournal, Record};
use rastok::node;
use rastok::plan::GraphVersion;
use rastok::runtime::execution::Execution;
use rastok::runtime::execution::driver_polling::AcceptAnyCompletion;
use rastok::runtime::execution::driver_polling::DriverPoller;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
struct TestRoot(PathBuf);

impl TestRoot {
    fn new(label: &str) -> Self {
        let nonce = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "rastok-file-{label}-{}-{nonce}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("the test root is writable");
        Self(root)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn source(mode: &str, path: &str, max_read: Option<&str>) -> String {
    let input = if mode == "replace" {
        "array<byte>"
    } else {
        "variant"
    };
    let max_read = max_read
        .map(|limit| format!("\n    max_read = \"{limit}\""))
        .unwrap_or_default();
    format!(
        r#"
graph file_probe : App {{
  input in: {input}

  connector file : File {{
    mode = {mode}
    path = "{path}"{max_read}
  }}

  in -> file
  file.out -> out
  file.exit -> nothing
}}
"#
    )
}

fn submission(data: Data) -> IngressProposal {
    IngressProposal {
        provenance: IngressProvenance::single(
            node::Path::new(["test"]).expect("a valid test provenance"),
        ),
        draft: EnvelopeDraft {
            port: node::Port::new("in").expect("the conventional port"),
            data,
            ext: Namespace::new(),
        },
        sequence: IngressSequence::Next,
        session: None,
    }
}

fn compile_file(source: &str) -> rastok::plan::ValidatedExecutionPlan {
    compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("the File probe compiles")
    .plan
}

fn registry(root: &Path) -> DriverRegistry {
    DriverRegistry::default()
        .try_with(Box::new(
            FileFactory::try_new(root).expect("the built-in File id is canonical"),
        ))
        .expect("File is registered once")
}

fn drive(
    execution: &mut Execution<'_>,
    journal: &mut MemJournal,
    drivers: &mut RuntimeDrivers<'_>,
) {
    for _ in 0..2_000 {
        execution
            .run_ready_with_drivers(journal, drivers)
            .expect("ready File work commits");
        execution
            .poll_drivers(journal, drivers)
            .expect("the File boundary pumps");
        if execution.is_stable() {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("the File invocation did not become stable");
}

fn source_exit_cases(execution: &Execution<'_>) -> Vec<String> {
    execution
        .envelope_views()
        .iter()
        .filter_map(|observed| {
            if observed.node.is_none() || observed.port.name() != "exit" {
                return None;
            }
            let Data::Materialized(Value::TaggedUnion(tagged)) = observed.envelope.data() else {
                return None;
            };
            Some(tagged.case.clone())
        })
        .collect()
}

fn source_bytes(execution: &Execution<'_>) -> Vec<Vec<u8>> {
    execution
        .envelope_views()
        .iter()
        .filter_map(|observed| {
            if observed.node.is_none() || observed.port.name() != "out" {
                return None;
            }
            match observed.envelope.data() {
                Data::Encoded { bytes, .. } => Some(bytes.to_vec()),
                Data::Materialized(Value::Bytes(bytes)) => Some(bytes.clone()),
                _ => None,
            }
        })
        .collect()
}

fn run_observed(root: &Path, source: &str, data: Data) -> (MemJournal, Vec<String>, Vec<Vec<u8>>) {
    let plan = compile_file(source);
    let registry = registry(root);
    let mut drivers = RuntimeDrivers::prepare(&plan, &registry).expect("File binds");
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&plan, GraphVersion(1));
    execution.enable_envelope_views();
    execution
        .accept_input(&mut journal, submission(data))
        .expect("the input is admitted");
    drive(&mut execution, &mut journal, &mut drivers);
    let exits = source_exit_cases(&execution);
    let bytes = source_bytes(&execution);
    (journal, exits, bytes)
}

#[test]
fn read_publishes_one_complete_bounded_value_then_completed() {
    let root = TestRoot::new("read");
    std::fs::write(root.path().join("artifact.bin"), [0, 1, 2, 255]).expect("the fixture writes");

    let (_, exits, outputs) = run_observed(
        root.path(),
        &source("read", "artifact.bin", Some("4B")),
        Data::materialized(Value::Null),
    );

    assert_eq!(outputs, [vec![0, 1, 2, 255]]);
    assert_eq!(exits, ["Completed"]);
}

#[test]
fn an_invocation_path_selects_the_real_file_before_open() {
    let root = TestRoot::new("dynamic-path");
    std::fs::create_dir(root.path().join("objects")).expect("the fixture directory exists");
    std::fs::write(root.path().join("objects/report.bin"), b"selected")
        .expect("the fixture writes");
    let source = r#"
graph dynamic_file : App {
  input in: string

  connector file : File {
    mode = read
    path = data as string
  }

  in -> file
  file.out -> out
  file.exit -> nothing
}
"#;

    let (_, exits, outputs) = run_observed(
        root.path(),
        source,
        Data::materialized(Value::String(String::from("objects/report.bin"))),
    );

    assert_eq!(outputs, [b"selected".to_vec()]);
    assert_eq!(exits, ["Completed"]);
}

#[test]
fn file_pressure_keeps_the_same_intent_pending_until_a_worker_returns() {
    use rastok::connector::driver::OutboundDrivers;
    use rastok::connector::exchange::CallStart;

    let root = TestRoot::new("pressure");
    let plan = compile_file(
        r#"
graph files : App {
  input in: string
  connector file : File {
    instance = { key = (data as? string).orValue("unknown") }
    lifetime = { kind = persistent }
    mode = read
    path = "missing"
  }
  in -> file
  file.out -> out
  file.exit -> nothing
}
"#,
    );
    let registry = registry(root.path());
    let mut drivers = RuntimeDrivers::prepare(&plan, &registry).unwrap();
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&plan, GraphVersion(1));
    for i in 0..9 {
        execution
            .accept_input(
                &mut journal,
                submission(Data::materialized(Value::String(i.to_string()))),
            )
            .unwrap();
        execution
            .run_ready_with_drivers(&mut journal, &mut drivers)
            .unwrap();
    }
    let calls = journal.open_calls();
    assert_eq!(calls.len(), 9);
    // No result has been collected. Even a completed or cancelled job
    // still occupies its slot until its worker reports back.
    for call in &calls[..8] {
        let request = journal.find_envelope(call.emitting_id).unwrap();
        assert_eq!(drivers.start(call, &request).unwrap(), CallStart::Started);
    }
    let waiting = &calls[8];
    let request = journal.find_envelope(waiting.emitting_id).unwrap();
    assert_eq!(
        drivers.start(waiting, &request).unwrap(),
        CallStart::Pending
    );
    drivers
        .cancel(&calls[0].connector_path, &calls[0].call_id)
        .unwrap();
    assert_eq!(
        drivers.start(waiting, &request).unwrap(),
        CallStart::Pending
    );
    let mut started = false;
    for _ in 0..2000 {
        for response in drivers.poll_responses().unwrap() {
            if response.call_id == waiting.call_id {
                assert!(started, "pressure is not a completion");
                return;
            }
        }
        if !started {
            started = drivers.start(waiting, &request).unwrap() == CallStart::Started;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("the pending intent never completed");
}

#[cfg(unix)]
#[test]
fn a_fifo_without_a_writer_is_not_a_file_and_does_not_block_open() {
    let root = TestRoot::new("fifo");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(root.path().join("pipe"))
            .status()
            .unwrap()
            .success()
    );
    let (_, exits, outputs) = run_observed(
        root.path(),
        &source("read", "pipe", None),
        Data::materialized(Value::Null),
    );
    assert!(outputs.is_empty());
    assert_eq!(exits, ["NotAFile"]);
}

#[test]
fn read_refusals_never_publish_partial_bytes() {
    let root = TestRoot::new("read-refusals");
    std::fs::write(root.path().join("large.bin"), b"too large").expect("the fixture writes");
    std::fs::create_dir(root.path().join("directory")).expect("the fixture directory exists");

    for (path, expected) in [
        ("missing.bin", "NotFound"),
        ("directory", "NotAFile"),
        ("large.bin", "ReadLimitExceeded"),
    ] {
        let (_, exits, outputs) = run_observed(
            root.path(),
            &source("read", path, Some("4B")),
            Data::materialized(Value::Null),
        );
        assert!(outputs.is_empty(), "{path} must not leak partial bytes");
        assert_eq!(exits, [expected]);
    }
}

#[test]
#[cfg(unix)]
fn replace_atomically_swaps_the_file_and_emits_no_data_output() {
    let root = TestRoot::new("replace");
    let target = root.path().join("artifact.bin");
    std::fs::write(&target, b"before").expect("the fixture writes");

    let (_, exits, outputs) = run_observed(
        root.path(),
        &source("replace", "artifact.bin", None),
        Data::materialized(Value::Bytes(b"after".to_vec())),
    );

    assert_eq!(std::fs::read(target).expect("the result reads"), b"after");
    assert!(outputs.is_empty(), "replace success has no `out`");
    assert_eq!(exits, ["Completed"]);
    assert!(
        std::fs::read_dir(root.path())
            .expect("the root lists")
            .all(|entry| !entry
                .expect("a directory entry")
                .file_name()
                .to_string_lossy()
                .starts_with(".rastok-")),
        "the same-directory staging file is reclaimed"
    );
}

#[test]
fn replace_may_create_the_final_file_without_creating_its_parents() {
    let root = TestRoot::new("replace-create");
    let (_, exits, outputs) = run_observed(
        root.path(),
        &source("replace", "created.bin", None),
        Data::materialized(Value::Bytes(b"created".to_vec())),
    );

    assert_eq!(
        std::fs::read(root.path().join("created.bin")).expect("the created file reads"),
        b"created"
    );
    assert!(outputs.is_empty());
    assert_eq!(exits, ["Completed"]);
}

#[test]
fn an_invalid_logical_path_refuses_before_an_outbound_open() {
    let root = TestRoot::new("invalid");
    let (journal, exits, outputs) = run_observed(
        root.path(),
        &source("read", "../outside", None),
        Data::materialized(Value::Null),
    );

    assert_eq!(exits, ["InvalidPath"]);
    assert!(outputs.is_empty());
    assert!(
        journal
            .records()
            .iter()
            .all(|record| !matches!(record, Record::Egress(_))),
        "pure preparation refusal opens no external obligation"
    );
}

#[test]
fn filesystem_observation_begins_only_after_the_outbound_open() {
    let root = TestRoot::new("journal-before-file");
    let target = root.path().join("late.bin");
    let plan = compile_file(&source("read", "late.bin", None));
    let registry = registry(root.path());
    let mut drivers = RuntimeDrivers::prepare(&plan, &registry).expect("File binds");
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&plan, GraphVersion(1));
    execution.enable_envelope_views();
    execution
        .accept_input(&mut journal, submission(Data::materialized(Value::Null)))
        .expect("the trigger is admitted");

    execution
        .run_ready_with_drivers(&mut journal, &mut drivers)
        .expect("request preparation and EGRESS open succeed");
    assert_eq!(journal.open_calls().len(), 1);
    assert!(
        !target.exists(),
        "preparation did not create or inspect a result"
    );
    std::fs::write(&target, b"visible-after-open").expect("the external file appears");

    drive(&mut execution, &mut journal, &mut drivers);
    assert_eq!(source_bytes(&execution), [b"visible-after-open".to_vec()]);
    assert_eq!(source_exit_cases(&execution), ["Completed"]);
}

#[test]
fn replay_of_an_open_replace_never_reexecutes_the_file_effect() {
    let root = TestRoot::new("replay");
    let target = root.path().join("artifact.bin");
    std::fs::write(&target, b"before-open").expect("the fixture writes");
    let plan = compile_file(&source("replace", "artifact.bin", None));
    let registry = registry(root.path());
    let mut journal = MemJournal::new(GraphVersion(1));
    let mut execution = Execution::new(&plan, GraphVersion(1));
    execution
        .accept_input(
            &mut journal,
            submission(Data::materialized(Value::Bytes(b"sealed".to_vec()))),
        )
        .expect("the input is admitted");
    {
        let mut drivers = RuntimeDrivers::prepare(&plan, &registry).expect("File binds");
        execution
            .run_ready_with_drivers(&mut journal, &mut drivers)
            .expect("the call opens without starting the Driver");
    }
    assert_eq!(journal.open_calls().len(), 1);
    std::fs::write(&target, b"changed-after-open").expect("the external change writes");

    let mut resumed = DriverPoller::resume(&journal);
    let mut drivers = RuntimeDrivers::prepare(&plan, &registry).expect("File rebinds");
    for _ in 0..3 {
        let batch = resumed
            .poll_drivers(
                &mut journal,
                &mut drivers,
                &AcceptAnyCompletion,
                rastok::time::LogicalTime::ZERO,
            )
            .expect("resume is a pure journal fold");
        assert!(batch.events.is_empty());
        std::thread::sleep(Duration::from_millis(5));
    }

    assert_eq!(
        std::fs::read(target).expect("the external version remains"),
        b"changed-after-open"
    );
    assert_eq!(
        journal.open_calls().len(),
        1,
        "recovery triage owns re-call"
    );
}
