// A test harness drives the OS on purpose; the frontier lints
// guard the core modules, not the evidence.
#![allow(clippy::disallowed_types, clippy::disallowed_methods)]
//! The binary, end to end: the M0 minimal-evidence chain driven the
//! way a user drives it — `check`, `run` against a real child
//! process, `simulate` against the scripted lab.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Connector probes release a chosen ephemeral port before the child binds it.
/// A concurrently starting UI listener can claim that port, so all test-owned
/// loopback listeners share this guard. Pure and subprocess-only CLI tests
/// remain parallel; this does not claim a port lease against unrelated hosts.
/// The mutex contains no shared data. A failed probe must not poison the
/// remaining probes into reporting its assertion as their own failure.
#[cfg(any(
    feature = "hosted-http12",
    feature = "hosted-websocket",
    feature = "hosted-ui"
))]
static LIVE_NETWORK_CLI_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn example() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/echo.rkg")
}

#[cfg(feature = "hosted-ui")]
fn keyed_retry_example() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ui-two-retries.rkg")
}

fn rastok() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rastok"));
    command.env_remove("RUST_LOG");
    command
}

#[test]
fn new_creates_one_executable_graph_with_a_lab_without_overwriting() {
    let dir = std::env::temp_dir().join(format!("rastok-new-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temporary directory");
    let path = dir.join("hello-world.rkg");
    let _ = std::fs::remove_file(&path);
    let created = rastok()
        .current_dir(&dir)
        .args(["new", "hello-world"])
        .output()
        .unwrap();
    assert!(created.status.success(), "{created:?}");
    let source = std::fs::read_to_string(&path).unwrap();
    assert!(source.contains("graph hello_world : App"));
    assert!(source.contains("lab hello_world"));
    let checked = rastok().arg("check").arg(&path).output().unwrap();
    assert!(
        checked.status.success() && checked.stderr.is_empty(),
        "{checked:?}"
    );
    let simulated = rastok().arg("simulate").arg(&path).output().unwrap();
    assert!(simulated.status.success(), "{simulated:?}");
    assert!(simulated.stderr.is_empty(), "{simulated:?}");
    assert!(
        String::from_utf8_lossy(&simulated.stdout).contains("PASS hello_world.roundtrip_greeting")
    );
    let repeated = rastok()
        .current_dir(&dir)
        .args(["new", "hello-world"])
        .output()
        .unwrap();
    assert!(!repeated.status.success());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
    for name in [
        "../escape",
        "bad/name",
        "-flag",
        "1name",
        "a\nb",
        "hello.rkg",
    ] {
        let refused = rastok()
            .current_dir(&dir)
            .args(["new", name])
            .output()
            .unwrap();
        assert_eq!(refused.status.code(), Some(2), "{name:?}: {refused:?}");
    }
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn a_bare_app_filename_resolves_assets_like_an_explicit_current_directory() {
    let check = |file: &str| {
        rastok()
            .current_dir(example().parent().unwrap())
            .args(["check", file])
            .output()
            .unwrap()
    };
    let explicit = check("./agent-chat.rkg");
    let bare = check("agent-chat.rkg");
    assert!(explicit.status.success(), "{explicit:?}");
    assert!(bare.status.success(), "{bare:?}");
    assert_eq!(
        bare.stdout, explicit.stdout,
        "the plan hash must not change"
    );
}

#[test]
fn a_closed_stdout_is_not_a_cli_panic() {
    for args in [
        &["--help"][..],
        &["--version"],
        &["check", "../../examples/echo.rkg"],
        &["connectors"],
        &["connectors", "--json"],
        &["simulate", "../../examples/echo.rkg"],
    ] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let output = rastok()
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(args)
            .stdout(writer)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
    }
    // Losing the reader must not turn a failed scenario into a pass.
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let failed = rastok()
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "simulate",
            "../../examples/echo.rkg",
            "--compare",
            "missing-traces",
        ])
        .stdout(writer)
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    assert!(failed.stderr.is_empty(), "{failed:?}");
}

#[test]
fn check_accepts_the_example_and_prints_its_hash() {
    let output = rastok()
        .arg("check")
        .arg(example())
        .output()
        .expect("the binary runs");
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("semantic hash"), "{stdout}");
}

#[test]
fn check_renders_a_semantic_refusal_in_the_rustc_shape() {
    let path = std::env::temp_dir().join("rastok-cli-evidence-bad.rkg");
    // A real semantic rule, not a parser accident: an emission
    // leaving by an input port.
    std::fs::write(
        &path,
        "graph g : App {\n  operator o {\n    on in { in = . }\n  }\n  in -> o -> out\n}\n",
    )
    .expect("a writable temp dir");
    let output = rastok()
        .arg("check")
        .arg(&path)
        .output()
        .expect("the binary runs");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("error[E-PORT-DIRECTION]"), "{stderr}");
    assert!(stderr.contains(":3:"), "line and column: {stderr}");
    assert!(stderr.contains("^^"), "the underline: {stderr}");
}

#[cfg(unix)]
#[test]
fn the_resident_dialogue_example_echoes_a_real_json_line_on_out() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let source =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/agent-dialogue.rkg");
    let mut child = rastok()
        .arg("run")
        .arg(source)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (sent, received) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut lines = BufReader::new(stdout).lines();
        let _ = sent.send(lines.next().transpose());
        lines.collect::<std::io::Result<Vec<_>>>()
    });
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"hello from cat\n")
        .unwrap();
    let response = received.recv_timeout(std::time::Duration::from_secs(15));
    let pid = child.id().to_string();
    let children = Command::new("pgrep")
        .args(["-P", &pid, "-x", "cat"])
        .output()
        .unwrap();
    let interrupted = Command::new("kill").args(["-INT", &pid]).output().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    if child.try_wait().unwrap().is_none() {
        let _ = child.kill();
    }
    let output = child.wait_with_output().unwrap();
    let trailing = reader.join().unwrap().unwrap();
    assert!(
        interrupted.status.success()
            && (output.status.success() || output.status.signal() == Some(2)),
        "{output:?}"
    );
    assert!(
        output.stderr.is_empty() && trailing.is_empty(),
        "{output:?} {trailing:?}"
    );
    let children = String::from_utf8(children.stdout).unwrap();
    let pids: Vec<_> = children.split_whitespace().collect();
    assert_eq!(pids.len(), 1, "one resident cat answered");
    let alive = || {
        Command::new("kill")
            .args(["-0", pids[0]])
            .output()
            .unwrap()
            .status
            .success()
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!alive(), "interrupting run left its cat process behind");
    let line = response
        .expect("the real child answers before timeout")
        .unwrap();
    let text = line
        .as_deref()
        .and_then(|s| s.strip_prefix("out: "))
        .unwrap_or_else(|| {
            panic!(
                "expected a reply on out, got {line:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            )
        });
    let reply: serde_json::Value = serde_json::from_str(text).unwrap();
    let page = include_str!("../../../docs/site/examples/06-agent-gateway.md");
    assert!(page.contains(&format!("```text\nout: {text}\n```")));
    assert_eq!(
        reply,
        serde_json::json!({"tenant":"local", "answer":"hello from cat"})
    );
}

#[test]
fn check_refuses_the_execution_ui_by_name() {
    let output = rastok()
        .arg("check")
        .arg(example())
        .arg("--ui")
        .output()
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--ui is available only for `simulate`"),
        "{stderr}"
    );
}

#[cfg(not(feature = "hosted-ui"))]
#[test]
fn a_reduced_binary_refuses_the_ui_capability_by_name() {
    let output = rastok()
        .arg("simulate")
        .arg(example())
        .arg("--ui")
        .output()
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("requires a build with the `hosted-ui` feature"),
        "{stderr}"
    );
}

#[test]
fn a_ui_port_without_the_ui_is_a_usage_error() {
    let output = rastok()
        .arg("simulate")
        .arg(example())
        .args(["--ui-port", "8123"])
        .output()
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--ui-port requires --ui"), "{stderr}");
}

#[test]
fn check_without_a_source_reports_its_own_usage() {
    let output = rastok().arg("check").output().expect("the binary runs");
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "error: `rastok check` needs at least one source file\nusage: rastok check <file.rkg>...\n"
    );
}

#[test]
fn run_without_a_source_refuses_before_loading_options() {
    for options in [
        vec![],
        vec!["--json-logs"],
        vec!["--deployment", "missing.json"],
    ] {
        let output = rastok()
            .arg("run")
            .args(options)
            .output()
            .expect("the binary runs");
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            concat!(
                "error: `rastok run` needs at least one source file\n",
                "usage: rastok run <file.rkg>... [--file-root <dir>] [--deployment <profile.json>] [--json-logs] [--record <file.rkr>]\n",
            )
        );
    }
}

#[test]
fn simulate_without_a_source_refuses_before_loading_options() {
    for options in [
        vec![],
        vec!["--ui"],
        vec!["--ui", "--ui-port", "8123"],
        vec!["--deployment", "missing.json"],
    ] {
        let output = rastok()
            .arg("simulate")
            .args(options)
            .output()
            .expect("the binary runs");
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            concat!(
                "error: `rastok simulate` needs at least one source file\n",
                "usage: rastok simulate <file.rkg>... [--deployment <profile.json>] [--compare <dir> | --save <dir>] [--ui [--ui-port <port>]]\n",
            )
        );
    }
}

#[test]
fn cli_information_help_uses_stdout_and_succeeds_for_every_alias() {
    let mut help = None;
    for argument in ["--help", "-h", "help"] {
        let output = rastok().arg(argument).output().expect("the binary runs");
        assert_eq!(output.status.code(), Some(0), "{argument}: {output:?}");
        assert!(output.stderr.is_empty(), "{argument}: {output:?}");
        let stdout = String::from_utf8(output.stdout).expect("UTF-8 help");
        assert!(stdout.starts_with("usage: rastok "), "{stdout}");
        for command in [
            "new",
            "connectors",
            "check",
            "run",
            "replay",
            "simulate",
            "--resolve-open-api",
        ] {
            assert!(stdout.contains(&format!("rastok {command} ")), "{stdout}");
        }
        assert!(stdout.contains("--help") && stdout.contains("rastok --version | -V | version"));
        assert!(stdout.contains("--record <file.rkr>"), "{stdout}");
        assert!(stdout.contains("rastok replay <file.rkr>"), "{stdout}");
        if let Some(expected) = &help {
            assert_eq!(&stdout, expected);
        }
        help = Some(stdout);
    }
}

#[track_caller]
#[allow(clippy::expect_used)] // A subprocess failure must fail the test harness.
fn assert_command_help(command: &str, expected: &str) {
    for option in ["--help", "-h"] {
        let output = rastok()
            .args([command, option])
            .output()
            .expect("the binary runs");
        assert_eq!(
            output.status.code(),
            Some(0),
            "{command} {option}: {output:?}"
        );
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_eq!(output.stdout, expected.as_bytes());
    }
}

#[test]
fn command_help_for_new() {
    assert_command_help(
        "new",
        concat!(
            "usage: rastok new <name>\n\n",
            "Creates <name>.rkg: an App, a typed Operator and a Lab scenario.\n",
            "Use a bare name, without a path or extension. Existing files are never overwritten.\n\n",
            "  -h, --help  print this help\n",
        ),
    );
}

#[test]
fn command_help_for_check() {
    assert_command_help(
        "check",
        concat!(
            "usage: rastok check <file.rkg>...\n\n",
            "Checks types, wiring and Contracts, then prints the Node count and semantic hash.\n",
            "It neither executes the App nor writes a plan file.\n\n",
            "  -h, --help  print this help\n",
        ),
    );
}

#[test]
fn command_help_for_run() {
    assert_command_help(
        "run",
        concat!(
            "usage: rastok run <file.rkg>... [--file-root <dir>] [--deployment <profile.json>] [--json-logs] [--record <file.rkr>]\n\n",
            "Executes the App with physical Drivers. Each line of standard input is submitted\n",
            "as a string; App outputs go to standard output.\n\n",
            "  --file-root <dir>            enable the File Driver inside this root\n",
            "  --deployment <profile.json>  boot settings, secret coordinates and attestations\n",
            "  --json-logs                  structured events on standard error\n",
            "  --record <file.rkr>          write a diagnostic recording; refuses an existing path\n",
            "  RUST_LOG=rastok=info         show host diagnostics on standard error\n",
            "  -h, --help                   print this help\n",
        ),
    );
}

#[test]
fn command_help_for_simulate() {
    assert_command_help(
        "simulate",
        concat!(
            "usage: rastok simulate <file.rkg>... [--deployment <profile.json>] [--compare <dir> | --save <dir>] [--ui [--ui-port <port>]]\n\n",
            "Simulation uses Lab mocks and virtual time, not physical Drivers.\n",
            "Without --ui, it runs every scenario. A unit without a Lab refuses.\n\n",
            "  --deployment <profile.json>  supply boot values and attestations needed by the graph\n",
            "  --compare <dir>              compare with reviewed traces; exclusive with --save\n",
            "  --save <dir>                 create or replace reference traces; exclusive with --compare\n",
            "  --ui                        open a paused debugger; requires hosted-ui\n",
            "  --ui-port <port>             select a nonzero TCP port; requires --ui\n",
            "  -h, --help                   print this help\n",
        ),
    );
}

#[test]
fn command_help_for_replay() {
    assert_command_help(
        "replay",
        concat!(
            "usage: rastok replay <file.rkr> [--ui [--ui-port <port>]]\n\n",
            "Prints App outputs on stdout and a record-count/seal summary on stderr,\n",
            "without Driver I/O. Replay needs no original source.\n\n",
            "  --ui             open read-only recorded history; requires hosted-ui\n",
            "  --ui-port <port>  select a nonzero TCP port; requires --ui\n",
            "  -h, --help        print this help\n",
        ),
    );
}

#[test]
fn command_help_for_connectors() {
    assert_command_help(
        "connectors",
        concat!(
            "usage: rastok connectors [--json]\n\n",
            "Lists Contracts, modes, ports, settings, installed implementations,\n",
            "Lab bindings and untested cases. Neither constructs a Driver nor probes a service.\n\n",
            "  --json     produce the machine-readable catalogue on stdout\n",
            "  -h, --help  print this help\n",
        ),
    );
}

#[test]
fn command_help_for_openapi_resolution() {
    assert_command_help(
        "--resolve-open-api",
        concat!(
            "usage: rastok --resolve-open-api <project-dir> [--check]\n\n",
            "Matches static HTTP endpoints to OpenAPI 3.0/3.1 documents and writes\n",
            "openapi.generated.rkg types, leaving authored sources untouched.\n\n",
            "  --check    write nothing and refuse missing or stale output\n",
            "  -h, --help  print this help\n",
        ),
    );
}

#[test]
fn cli_information_version_uses_the_package_version_on_stdout() {
    for argument in ["--version", "-V", "version"] {
        let output = rastok().arg(argument).output().expect("the binary runs");
        assert_eq!(output.status.code(), Some(0), "{argument}: {output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_eq!(
            output.stdout,
            format!("rastok {}\n", env!("CARGO_PKG_VERSION")).as_bytes()
        );
    }
}

#[test]
fn cli_information_does_not_hide_missing_commands_or_extra_arguments() {
    for arguments in [
        vec![],
        vec!["unknown"],
        vec!["--help", "unexpected"],
        vec!["-h", "unexpected"],
        vec!["help", "unexpected"],
        vec!["--version", "unexpected"],
        vec!["-V", "unexpected"],
        vec!["version", "unexpected"],
    ] {
        let output = rastok().args(&arguments).output().expect("the binary runs");
        assert_eq!(output.status.code(), Some(2), "{arguments:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{arguments:?}: {output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).starts_with("usage: rastok "));
    }
}

#[test]
fn cli_information_help_and_the_guide_share_the_command_syntax() {
    let output = rastok().arg("--help").output().expect("the binary runs");
    assert!(output.status.success(), "{output:?}");
    let guide = include_str!("../../../docs/site/guide/09-command-line.md");
    for line in String::from_utf8(output.stdout)
        .expect("UTF-8 help")
        .lines()
    {
        let syntax = line.trim().strip_prefix("usage: ").unwrap_or(line.trim());
        assert!(
            guide.contains(syntax),
            "undocumented command syntax: {syntax}"
        );
    }
}

#[cfg(feature = "hosted-ui")]
#[test]
fn debugger_url_is_plain_text_when_stdout_is_piped() {
    use std::io::BufRead as _;

    let _network_guard = LIVE_NETWORK_CLI_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut child = rastok()
        .arg("simulate")
        .arg(example())
        .arg("--ui")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the UI binary starts");
    let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    // Do not print capability-bearing output even when this assertion fails.
    assert!(
        !line.contains('\x1b'),
        "piped output has no terminal escapes"
    );
    let url = line.trim().strip_prefix("ui: http://").unwrap();
    let (address, token) = url.split_once("/?token=").unwrap();
    let address: std::net::SocketAddr = address.parse().unwrap();
    assert!(!token.is_empty());
    let origin = format!("http://{address}");
    let headers = [
        ("Origin", origin.as_str()),
        ("X-Rastok-Controller", "plain-url-cli-test"),
    ];
    assert!(
        ui_http(
            address,
            &format!("POST /api/control/claim?token={token}"),
            &headers
        )
        .starts_with("HTTP/1.1 200")
    );
    assert!(
        ui_http(
            address,
            &format!("POST /api/command/close?token={token}"),
            &headers
        )
        .starts_with("HTTP/1.1 202")
    );
    assert!(child.wait().unwrap().success());
}

#[cfg(feature = "hosted-ui")]
#[test]
fn simulate_ui_starts_paused_and_retains_the_completed_run_until_close() {
    use std::io::{BufRead as _, Read as _};

    let _network_guard = LIVE_NETWORK_CLI_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut child = rastok()
        .arg("simulate")
        .arg(example())
        .arg("--ui")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the UI binary starts");
    let stdout = child.stdout.take().expect("stdout is piped");
    let mut stdout = std::io::BufReader::new(stdout);
    let mut url_line = String::new();
    stdout
        .read_line(&mut url_line)
        .expect("the UI URL is printed");
    let url = url_line
        .trim()
        .strip_prefix("ui: http://")
        .expect("the URL uses the documented prefix");
    let (address, token) = url
        .split_once("/?token=")
        .expect("the URL carries one capability");
    let address: std::net::SocketAddr = address.parse().expect("the address parses");

    let snapshot = ui_snapshot(address, token);
    assert_eq!(snapshot["execution"]["state"], "paused");
    assert_eq!(snapshot["mode"], "simulate");
    assert!(
        snapshot["execution"]["legal_commands"]
            .as_array()
            .is_some_and(|commands| commands.iter().any(|command| command == "step")),
        "the primary Step control is usable at the initial scenario boundary: {snapshot}"
    );
    assert!(snapshot["topology"]["activity"].is_null());
    assert!(
        snapshot["topology"]["edges"]
            .as_array()
            .is_some_and(|edges| edges.iter().all(|edge| {
                edge["queued_count"] == "0" && edge["mailbox"].as_array().is_some_and(Vec::is_empty)
            })),
        "a fresh graph starts with no invented edge traffic: {snapshot}"
    );

    let origin = format!("http://{address}");
    let headers = [
        ("Origin", origin.as_str()),
        ("X-Rastok-Controller", "cli-test"),
    ];
    let claim = ui_http(
        address,
        &format!("POST /api/control/claim?token={token}"),
        &headers,
    );
    assert!(claim.starts_with("HTTP/1.1 200"), "{claim}");
    let transactions_before_action = transaction_observation_count(&snapshot);
    let action = ui_http(
        address,
        &format!("POST /api/command/step?token={token}"),
        &headers,
    );
    assert!(action.starts_with("HTTP/1.1 202"), "{action}");
    let after_action = wait_ui_snapshot(address, token, |snapshot| {
        snapshot["scenario"]["current"]["next_action_index"] == 1
    });
    assert_eq!(
        transaction_observation_count(&after_action),
        transactions_before_action,
        "the initial Step applies one authored action without also running an Execution transaction"
    );
    assert_eq!(
        after_action["topology"]["activity"]["kind"],
        "scenario-action"
    );
    assert!(after_action["topology"]["activity"]["node"].is_null());
    assert_eq!(after_action["topology"]["activity"]["ordinal"], 1);
    assert!(
        after_action["topology"]["activity"]["routes"]
            .as_array()
            .is_some_and(|routes| routes
                .iter()
                .any(|route| { route["route"] == ".in>relay.in" && route["phase"] == "admitted" })),
        "the first Step names the exact moving envelope route: {after_action}"
    );
    assert_eq!(
        topology_edge(&after_action, ".in>relay.in")["queued_count"],
        "1",
        "the admitted envelope is currently waiting on its exact edge"
    );
    let mailbox = topology_edge(&after_action, ".in>relay.in")["mailbox"]
        .as_array()
        .expect("the exact mailbox FIFO is inspectable");
    assert_eq!(mailbox.len(), 1);
    assert_eq!(mailbox[0]["position"], 0);
    assert_eq!(mailbox[0]["node"], "relay");
    assert_eq!(mailbox[0]["port"], "in");
    assert_eq!(mailbox[0]["envelope_id"], mailbox[0]["origin_id"]);
    let transactions_before = transaction_observation_count(&after_action);
    let step = ui_http(
        address,
        &format!("POST /api/command/step?token={token}"),
        &headers,
    );
    assert!(step.starts_with("HTTP/1.1 202"), "{step}");
    let mut after_step = wait_ui_snapshot(address, token, |snapshot| {
        snapshot["revision"].as_u64() > after_action["revision"].as_u64()
    });
    assert_eq!(
        transaction_observation_count(&after_step),
        transactions_before + 1,
        "one Next transaction command commits one Execution transaction"
    );
    assert_eq!(after_step["topology"]["activity"]["kind"], "lifecycle");
    assert_eq!(after_step["topology"]["activity"]["ordinal"], 2);
    assert_eq!(
        after_step["topology"]["activity"]["routes"],
        serde_json::json!([]),
        "a lifecycle Step pulses its owner without inventing envelope motion"
    );
    assert_eq!(
        after_step["topology"]["activity"]["node"], "",
        "the first Execution transaction starts the root App instance"
    );
    let latest_record = after_step["history"]["records"]
        .as_array()
        .and_then(|records| records.last())
        .expect("the lifecycle transaction is retained");
    assert_eq!(latest_record["record_kind"], "instance-opened");
    assert_eq!(latest_record["trigger"], "l:start");
    assert_eq!(latest_record["summary"], "Instance opened · App · gen 0");
    assert_eq!(
        topology_edge(&after_step, "relay.out>shell.in")["queued_count"],
        "0",
        "a lifecycle transaction does not invent an emitted envelope"
    );

    for _ in 0..4 {
        if topology_edge(&after_step, "relay.out>shell.in")["queued_count"] == "1" {
            break;
        }
        let prior_revision = after_step["revision"].as_u64();
        let prior_transactions = transaction_observation_count(&after_step);
        let step = ui_http(
            address,
            &format!("POST /api/command/step?token={token}"),
            &headers,
        );
        assert!(step.starts_with("HTTP/1.1 202"), "{step}");
        after_step = wait_ui_snapshot(address, token, |snapshot| {
            snapshot["revision"].as_u64() > prior_revision
        });
        assert_eq!(
            transaction_observation_count(&after_step),
            prior_transactions + 1,
            "each click still advances exactly one Execution transaction"
        );
    }
    assert_eq!(after_step["topology"]["activity"]["node"], "relay");
    assert_eq!(
        topology_node(&after_step, "relay")["firing_count"],
        "2",
        "the Node lifecycle start and input handler are both exact transactions"
    );
    assert_eq!(
        topology_edge(&after_step, "relay.out>shell.in")["queued_count"],
        "1",
        "the emitted envelope is visibly waiting in the downstream mailbox"
    );
    assert_eq!(
        topology_edge(&after_step, "relay.out>shell.in")["mailbox"]
            .as_array()
            .map(Vec::len),
        Some(1),
        "the mailbox inspector and its count describe the same current FIFO"
    );

    for _ in 0..16 {
        if after_step["exchanges"]["calls"]
            .as_array()
            .is_some_and(|calls| calls.iter().any(|call| call["completion_recorded"] == true))
        {
            break;
        }
        let prior_revision = after_step["revision"].as_u64();
        let step = ui_http(
            address,
            &format!("POST /api/command/step?token={token}"),
            &headers,
        );
        assert!(step.starts_with("HTTP/1.1 202"), "{step}");
        after_step = wait_ui_snapshot(address, token, |snapshot| {
            snapshot["revision"].as_u64() > prior_revision
        });
    }
    assert!(
        after_step["exchanges"]["calls"]
            .as_array()
            .is_some_and(|calls| { calls.iter().any(|call| call["completion_recorded"] == true) }),
        "the returned Call is inspectable before its settlement handler runs: {after_step}"
    );
    assert!(
        after_step["history"]["deliveries"]
            .as_array()
            .is_some_and(|deliveries| !deliveries
                .iter()
                .any(|delivery| { delivery["node"].is_null() && delivery["port"] == "out" })),
        "the retained completion has not yet reached the graph output"
    );

    let run = ui_http(
        address,
        &format!("POST /api/command/run-to-completion?token={token}"),
        &headers,
    );
    assert!(run.starts_with("HTTP/1.1 202"), "{run}");

    let completed = wait_ui_snapshot(address, token, |snapshot| {
        snapshot["execution"]["state"] == "completed"
    });
    assert!(
        completed["history"]["records"]
            .as_array()
            .is_some_and(|records| !records.is_empty()),
        "completed history remains inspectable: {completed}"
    );
    assert!(
        completed["topology"]["edges"]
            .as_array()
            .is_some_and(|edges| edges.iter().all(|edge| edge["queued_count"] == "0")),
        "a completed run has no envelopes left in live mailboxes: {completed}"
    );
    assert!(
        topology_edge(&completed, "relay.out>shell.in")["mailbox"]
            .as_array()
            .is_some_and(Vec::is_empty),
        "the inspector does not confuse causal history with live mailbox contents"
    );
    let continuously_driven_records = completed["history"]["records"].clone();
    let continuously_driven_deliveries = completed["history"]["deliveries"].clone();
    let continuously_driven_steps = completed["topology"]["activity"]["ordinal"].clone();
    let reset = ui_http(
        address,
        &format!("POST /api/command/reset-scenario?token={token}"),
        &headers,
    );
    assert!(reset.starts_with("HTTP/1.1 202"), "{reset}");
    let reset = wait_ui_snapshot(address, token, |snapshot| {
        snapshot["execution"]["state"] == "paused"
            && snapshot["history"]["records"] == serde_json::json!([])
    });
    assert_eq!(reset["scenario"]["current"]["next_action_index"], 0);
    assert_eq!(reset["timeline"]["session"], 1);
    assert_eq!(reset["timeline"]["boundary"], 0);
    let retained = ui_http(
        address,
        &format!(
            "GET /api/snapshot?session=0&boundary={}&token={token}",
            completed["timeline"]["boundary"]
        ),
        &[],
    );
    assert!(retained.starts_with("HTTP/1.1 200"), "{retained}");
    let (_, retained_body) = retained.split_once("\r\n\r\n").expect("HTTP body");
    let retained: serde_json::Value = serde_json::from_str(retained_body).expect("JSON frame");
    assert_eq!(retained["history"], completed["history"]);
    assert_eq!(retained["timeline"]["session"], 0);
    assert_eq!(ui_snapshot(address, token)["timeline"]["session"], 1);
    let branch = ui_http(
        address,
        &format!("POST /api/command/branch-from?session=0&boundary=0&token={token}"),
        &headers,
    );
    assert!(branch.starts_with("HTTP/1.1 400"), "{branch}");
    assert!(branch.ends_with("unknown command"), "{branch}");
    let mut manually_stepped = reset;
    for _ in 0..64 {
        manually_stepped = wait_ui_snapshot(address, token, |snapshot| {
            matches!(
                snapshot["execution"]["state"].as_str(),
                Some("paused" | "completed")
            )
        });
        if manually_stepped["execution"]["state"] == "completed" {
            break;
        }
        let prior_revision = manually_stepped["revision"].as_u64();
        let step = ui_http(
            address,
            &format!("POST /api/command/step?token={token}"),
            &headers,
        );
        assert!(step.starts_with("HTTP/1.1 202"), "{step}");
        manually_stepped = wait_ui_snapshot(address, token, |snapshot| {
            snapshot["revision"].as_u64() > prior_revision
        });
    }
    assert_eq!(
        manually_stepped["execution"]["state"], "completed",
        "repeated Step reaches the ordinary scenario verdict: {manually_stepped}"
    );
    assert_eq!(
        manually_stepped["topology"]["activity"]["ordinal"], continuously_driven_steps,
        "Play and repeated Step cross exactly the same number of UI boundaries"
    );
    assert_eq!(
        manually_stepped["history"]["records"], continuously_driven_records,
        "Play and repeated Step retain the same causal sequence"
    );
    assert_eq!(
        manually_stepped["history"]["deliveries"], continuously_driven_deliveries,
        "Play and repeated Step observe the same delivered envelopes"
    );
    let close = ui_http(
        address,
        &format!("POST /api/command/close?token={token}"),
        &headers,
    );
    assert!(close.starts_with("HTTP/1.1 202"), "{close}");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while child
        .try_wait()
        .expect("child status is readable")
        .is_none()
    {
        if std::time::Instant::now() >= deadline {
            child.kill().expect("a stuck UI can be stopped");
            panic!("the UI process did not close");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let mut remainder = String::new();
    stdout
        .read_to_string(&mut remainder)
        .expect("remaining verdict reads");
    assert!(remainder.contains("PASS smoke.roundtrip"), "{remainder}");
}

#[cfg(feature = "hosted-ui")]
#[test]
fn simulation_step_keeps_a_silent_call_paused_and_reaches_the_next_lab_action() {
    use std::io::BufRead as _;

    let _network_guard = LIVE_NETWORK_CLI_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut child = rastok()
        .arg("simulate")
        .arg(keyed_retry_example())
        .arg("--ui")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the UI binary starts");
    let stdout = child.stdout.take().expect("stdout is piped");
    let mut stdout = std::io::BufReader::new(stdout);
    let mut url_line = String::new();
    stdout
        .read_line(&mut url_line)
        .expect("the UI URL is printed");
    let url = url_line
        .trim()
        .strip_prefix("ui: http://")
        .expect("the URL uses the documented prefix");
    let (address, token) = url
        .split_once("/?token=")
        .expect("the URL carries one capability");
    let address: std::net::SocketAddr = address.parse().expect("the address parses");
    let origin = format!("http://{address}");
    let headers = [
        ("Origin", origin.as_str()),
        ("X-Rastok-Controller", "silent-call-cli-test"),
    ];
    let claim = ui_http(
        address,
        &format!("POST /api/control/claim?token={token}"),
        &headers,
    );
    assert!(claim.starts_with("HTTP/1.1 200"), "{claim}");

    let mut snapshot = ui_snapshot(address, token);
    for _ in 0..16 {
        if snapshot["execution"]["awaiting_outbound_calls"] == 1 {
            break;
        }
        let prior_revision = snapshot["revision"].as_u64();
        let step = ui_http(
            address,
            &format!("POST /api/command/step?token={token}"),
            &headers,
        );
        assert!(step.starts_with("HTTP/1.1 202"), "{step}");
        snapshot = wait_ui_snapshot(address, token, |candidate| {
            candidate["revision"].as_u64() > prior_revision
        });
    }
    assert_eq!(snapshot["execution"]["awaiting_outbound_calls"], 1);
    assert_eq!(snapshot["execution"]["state"], "paused");
    assert_eq!(snapshot["topology"]["activity"]["kind"], "call-boundary");
    assert_eq!(snapshot["topology"]["activity"]["node"], "model");
    assert_eq!(snapshot["topology"]["activity"]["motion"], "outbound");
    assert_eq!(
        snapshot["topology"]["activity"]["detail"],
        "Call opened · model"
    );
    assert!(
        snapshot["execution"]["legal_commands"]
            .as_array()
            .is_some_and(|commands| commands.iter().any(|command| command == "step")),
        "a silent Call cannot strand manual stepping: {snapshot}"
    );

    let prior_revision = snapshot["revision"].as_u64();
    let step = ui_http(
        address,
        &format!("POST /api/command/step?token={token}"),
        &headers,
    );
    assert!(step.starts_with("HTTP/1.1 202"), "{step}");
    let after_expect = wait_ui_snapshot(address, token, |candidate| {
        candidate["revision"].as_u64() > prior_revision
    });
    assert_eq!(after_expect["execution"]["state"], "paused");
    assert_eq!(after_expect["scenario"]["current"]["next_action_index"], 2);
    assert_eq!(after_expect["scenario"]["current"]["last_action"], "expect");
    assert_eq!(after_expect["execution"]["awaiting_outbound_calls"], 1);

    let close = ui_http(
        address,
        &format!("POST /api/command/close?token={token}"),
        &headers,
    );
    assert!(close.starts_with("HTTP/1.1 202"), "{close}");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while child
        .try_wait()
        .expect("child status is readable")
        .is_none()
    {
        if std::time::Instant::now() >= deadline {
            child.kill().expect("a stuck UI can be stopped");
            panic!("the UI process did not close");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn run_refuses_the_simulation_only_debugger_before_effects() {
    let output = rastok()
        .arg("run")
        .arg(example())
        .arg("--ui")
        .output()
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty(), "no server or Driver starts");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("--ui is available only for `simulate`")
    );
}

#[cfg(feature = "hosted-ui")]
#[allow(clippy::expect_used)]
fn ui_snapshot(address: std::net::SocketAddr, token: &str) -> serde_json::Value {
    let response = ui_http(address, &format!("GET /api/snapshot?token={token}"), &[]);
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let body = response
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .expect("the HTTP response has a body");
    serde_json::from_str(body).expect("the snapshot is JSON")
}

#[cfg(feature = "hosted-ui")]
fn wait_ui_snapshot(
    address: std::net::SocketAddr,
    token: &str,
    condition: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let snapshot = ui_snapshot(address, token);
        if condition(&snapshot) {
            return snapshot;
        }
        assert!(std::time::Instant::now() < deadline, "the UI view advances");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(feature = "hosted-ui")]
fn transaction_observation_count(snapshot: &serde_json::Value) -> usize {
    snapshot["history"]["records"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|record| record["event"] == "rastok.transaction.committed")
        .count()
}

#[cfg(feature = "hosted-ui")]
#[allow(clippy::panic)]
fn topology_edge<'a>(snapshot: &'a serde_json::Value, route: &str) -> &'a serde_json::Value {
    snapshot["topology"]["edges"]
        .as_array()
        .and_then(|edges| edges.iter().find(|edge| edge["route"] == route))
        .unwrap_or_else(|| panic!("topology has no edge `{route}`: {snapshot}"))
}

#[cfg(feature = "hosted-ui")]
#[allow(clippy::panic)]
fn topology_node<'a>(snapshot: &'a serde_json::Value, path: &str) -> &'a serde_json::Value {
    snapshot["topology"]["nodes"]
        .as_array()
        .and_then(|nodes| nodes.iter().find(|node| node["path"] == path))
        .unwrap_or_else(|| panic!("topology has no node `{path}`: {snapshot}"))
}

#[cfg(feature = "hosted-ui")]
#[allow(clippy::expect_used)]
fn ui_http(address: std::net::SocketAddr, request_line: &str, headers: &[(&str, &str)]) -> String {
    use std::io::{Read as _, Write as _};

    let mut stream = std::net::TcpStream::connect(address).expect("the UI accepts loopback");
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .expect("the UI probe is bounded");
    let mut request = format!("{request_line} HTTP/1.1\r\nHost: {address}\r\n");
    for (name, value) in headers {
        request.push_str(name);
        request.push_str(": ");
        request.push_str(value);
        request.push_str("\r\n");
    }
    request.push_str("Content-Length: 0\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .expect("the UI request writes");
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .expect("the UI response reads");
    response
}

#[test]
fn an_invalid_log_filter_warns_without_disclosing_it_or_disabling_the_journal() {
    for json in [false, true] {
        let mut run = rastok();
        run.arg("run")
            .arg(example())
            .env("RUST_LOG", "private_target=verbose");
        if json {
            run.arg("--json-logs");
        }
        let mut child = run
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"hello\n").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"hello\n");
        let logs = String::from_utf8(output.stderr).unwrap();
        assert_eq!(
            logs.matches("warning: RUST_LOG ignored:").count(),
            1,
            "{logs}"
        );
        assert!(!logs.contains("private_target"));
        assert!(!logs.contains("rastok.run.started"));
        assert_eq!(logs.contains("rastok.call.closed"), json);
    }
}

#[test]
#[cfg(unix)]
fn a_non_unicode_filter_cannot_hide_a_host_configuration_mistake() {
    use std::os::unix::ffi::OsStringExt as _;
    let output = rastok()
        .arg("run")
        .arg(example())
        .env("RUST_LOG", std::ffi::OsString::from_vec(vec![0xff]))
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        output.stderr,
        b"warning: RUST_LOG ignored: invalid Unicode\n"
    );
}

#[test]
fn hosted_logs_are_opt_in_filtered_and_do_not_copy_inputs() {
    for (filter, json) in [
        ("off", false),
        ("rastok=info", false),
        ("rastok::run=debug", false),
        ("rastok=info", true),
        ("off", true),
        ("hyper=trace", false),
    ] {
        let mut command = rastok();
        command.arg("run").arg(example()).env("RUST_LOG", filter);
        if json {
            command.arg("--json-logs");
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"private input\n")
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"private input\n");
        let logs = String::from_utf8(output.stderr).unwrap();
        assert!(!logs.contains("private input"), "{logs}");
        let enabled = filter.starts_with("rastok");
        assert_eq!(logs.contains("rastok.run.started"), enabled, "{logs}");
        assert_eq!(logs.contains("rastok.run.stopped"), enabled, "{logs}");
        assert_eq!(
            logs.contains("rastok.run.stdin_closed"),
            filter.ends_with("debug"),
            "{logs}"
        );
        assert_eq!(logs.contains("rastok.call.closed"), json, "{logs}");
        if json {
            for line in logs.lines() {
                let event: serde_json::Value = serde_json::from_str(line).unwrap();
                if event["event"] == "rastok.run.started" {
                    assert_eq!(event["level"], "INFO");
                }
            }
        } else if enabled {
            assert!(logs.contains("INFO rastok.run.started"), "{logs}");
        } else {
            assert!(logs.is_empty(), "{logs}");
        }
    }
}

#[test]
fn file_logs_report_one_waiting_call_and_its_handoff_without_paths() {
    let root = std::env::temp_dir().join(format!("rastok-pressure-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let mut graph = String::from("graph files : App { input in: string\n");
    // Nine distinct Connectors share eight workers. Only one Call waits,
    // regardless of how many completions arrive on the next poll.
    for i in 0..9 {
        graph.push_str(&format!(
            "connector f{i} : File {{ mode = read; path = \"private-filename\" }}\n\
             in -> f{i}; f{i}.out -> nothing; f{i}.exit -> nothing\n"
        ));
    }
    graph.push('}');
    let source = root.join("files.rkg");
    std::fs::write(&source, graph).unwrap();
    let mut child = rastok()
        .arg("run")
        .arg(&source)
        .arg("--file-root")
        .arg(&root)
        .env("RUST_LOG", "rastok::file=info")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"private input\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    std::fs::remove_file(source).unwrap();
    std::fs::remove_dir(root).unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "WARN rastok.file.saturated\nINFO rastok.file.handoff_resumed\n"
    );
}

#[test]
fn run_keeps_processing_after_its_output_reader_leaves_without_a_recording() {
    use std::io::BufRead as _;

    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut child = rastok()
        .arg("run")
        .arg(example())
        .arg("--json-logs")
        .env("RUST_LOG", "rastok::run=info")
        .stdin(Stdio::piped())
        .stdout(writer)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let logs = std::io::BufReader::new(child.stderr.take().unwrap());
    // Wait for the broken pipe itself, not an arbitrary delay. The next
    // submission cannot have been buffered before the reader left.
    let (closed, observed) = std::sync::mpsc::channel();
    let collect = std::thread::spawn(move || {
        let mut events = Vec::new();
        for line in logs.lines() {
            let event: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
            if event["event"] == "rastok.run.stdout_closed" {
                closed.send(()).unwrap();
            }
            events.push(event);
        }
        events
    });
    writeln!(input, "first").unwrap();
    observed
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    let second = writeln!(input, "second");
    drop(input);
    assert!(child.wait().unwrap().success());
    let events = collect.join().unwrap();
    second.unwrap();
    let count = |name: &str| events.iter().filter(|e| e["event"] == name).count();
    assert_eq!(count("rastok.run.stdout_closed"), 1);
    assert_eq!(count("rastok.call.closed"), 2);
    assert_eq!(count("rastok.run.stopped"), 1);
}

#[test]
fn closing_both_output_streams_keeps_record_and_replay_successful() {
    let path = std::env::temp_dir().join(format!("rastok-both-pipes-{}.rkr", std::process::id()));
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut child = rastok()
        .arg("run")
        .arg(example())
        .arg("--record")
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(writer.try_clone().unwrap())
        .stderr(writer.try_clone().unwrap())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"one\ntwo\n")
        .unwrap();
    let run = child.wait().unwrap();
    let replay = rastok().arg("replay").arg(&path).output().unwrap();
    let closed = rastok()
        .arg("replay")
        .arg(&path)
        .stdout(writer.try_clone().unwrap())
        .stderr(writer)
        .status()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(replay.status.success());
    assert_eq!(replay.stdout, b"one\ntwo\n");
    assert!(String::from_utf8_lossy(&replay.stderr).contains("completed recording"));
    assert!(run.success(), "{run}");
    assert!(closed.success(), "{closed}");
}

#[test]
fn a_closed_output_reader_does_not_truncate_an_explicit_recording() {
    let path = std::env::temp_dir().join(format!("rastok-pipe-{}.rkr", std::process::id()));
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut child = rastok()
        .arg("run")
        .arg(example())
        .arg("--record")
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(writer)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"first\nsecond\n")
        .unwrap();
    let run = child.wait_with_output().unwrap();
    let recording = rastok::recording::Recording::read(&path).unwrap();
    let replay = rastok().arg("replay").arg(&path).output().unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(run.status.success(), "{run:?}");
    assert!(
        recording.finished(),
        "the capture is sealed after stdin ends"
    );
    assert!(replay.status.success(), "{replay:?}");
    assert_eq!(replay.stdout, b"first\nsecond\n");
}

#[test]
fn continuous_stdin_yields_to_execution_before_filling_the_first_mailbox() {
    let mut child = rastok()
        .arg("run")
        .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/starter.rkg"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let send = std::thread::spawn(move || input.write_all(&b"world\n".repeat(4096)));
    let output = child.wait_with_output().unwrap();
    let sent = send.join().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    sent.unwrap();
    assert_eq!(output.stdout, b"Hello, world\n".repeat(4096));
}

#[test]
fn recording_and_json_logs_finish_together_and_replay_the_same_output() {
    use std::time::{Duration, Instant};
    let recording = std::env::temp_dir().join(format!("rastok-log-{}.rkr", std::process::id()));
    let mut child = rastok()
        .arg("run")
        .arg(example())
        .args(["--json-logs", "--record"])
        .arg(&recording)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"hello\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let output = child.wait_with_output().unwrap();
            let _ = std::fs::remove_file(recording);
            panic!("the logger blocked recording shutdown: {output:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    let replay = rastok().arg("replay").arg(&recording).output().unwrap();
    std::fs::remove_file(recording).unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"hello\n");
    assert!(replay.status.success(), "{replay:?}");
    assert_eq!(replay.stdout, output.stdout);
    let logs = String::from_utf8(output.stderr).unwrap();
    assert!(logs.contains("rastok.call.closed"), "{logs}");
    assert!(logs.contains("recorded:"), "{logs}");
}

#[test]
fn run_and_replay_share_the_lab_json_projection_and_redaction() {
    let root = std::env::temp_dir().join(format!("rastok-cli-output-json-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let source = root.join("output.rkg");
    let recording = root.join("output.rkr");
    std::fs::write(
        &source,
        r#"type Output = struct {
  line: string
  size: int
  private: string @sensitive(level = Restricted)
}
graph output : App {
  input in: string
  output out: Output
  operator wrap {
    input in: string
    output out: Output
    on in { out = { line = data, size = size(data), private = "private fixture" } }
  }
  in -> wrap -> out
}
"#,
    )
    .unwrap();
    let mut child = rastok()
        .arg("run")
        .arg(&source)
        .arg("--record")
        .arg(&recording)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"hello\n").unwrap();
    let original = child.wait_with_output().unwrap();
    assert!(original.status.success(), "{original:?}");
    std::fs::remove_file(source).unwrap();
    let replayed = rastok().arg("replay").arg(&recording).output().unwrap();
    assert!(replayed.status.success(), "{replayed:?}");
    assert_eq!(original.stdout, replayed.stdout);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&original.stdout).unwrap(),
        serde_json::json!({ "line": "hello", "size": 5, "private": { "redacted": true } }),
    );
    for bytes in [&original.stdout, &original.stderr, &replayed.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains("private fixture"));
    }
    assert!(String::from_utf8_lossy(&original.stderr).starts_with("recorded: "));
    assert!(String::from_utf8_lossy(&replayed.stderr).starts_with("replay: "));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn run_echoes_a_line_through_a_real_child_process() {
    let mut child = rastok()
        .arg("run")
        .arg(example())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary runs");
    child
        .stdin
        .take()
        .expect("a piped stdin")
        .write_all(b"salut\n")
        .expect("stdin accepts");
    let output = child.wait_with_output().expect("the run completes");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "salut\n");
}

#[test]
fn run_can_bind_the_real_file_driver_with_an_explicit_root() {
    let root = std::env::temp_dir().join(format!("rastok-cli-file-root-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("the File root is writable");
    std::fs::write(root.join("artifact.bin"), b"file payload").expect("the fixture writes");
    let source_path = root.join("file.rkg");
    std::fs::write(
        &source_path,
        r#"graph file_cli : App {
  input in: variant
  output out: array<byte>
  connector file : File {
    mode = read
    path = "artifact.bin"
  }
  in -> file -> out
  file.exit -> nothing
}
"#,
    )
    .expect("the graph writes");

    let mut child = rastok()
        .arg("run")
        .arg(&source_path)
        .args(["--file-root"])
        .arg(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary runs");
    child
        .stdin
        .take()
        .expect("a piped stdin")
        .write_all(b"read\n")
        .expect("stdin accepts");
    let output = child.wait_with_output().expect("the run completes");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "file payload\n");
    std::fs::remove_dir_all(root).expect("the File root is removable");
}

#[test]
fn a_recorded_file_run_replays_after_the_world_and_source_are_removed() {
    let root =
        std::env::temp_dir().join(format!("rastok-cli-recorded-file-{}", std::process::id()));
    std::fs::create_dir(&root).expect("unique recording fixture");
    let source = root.join("file.rkg");
    let artifact = root.join("input.bin");
    let recording = root.join("run.rkr");
    std::fs::write(&artifact, b"original world\n").unwrap();
    std::fs::write(
        &source,
        r#"graph file_read : App {
  input in: variant
  output out: array<byte>
  connector file : File { mode = read ; path = "input.bin" }
  in -> file -> out
  file.exit -> nothing
}"#,
    )
    .unwrap();
    let mut child = rastok()
        .arg("run")
        .arg(&source)
        .arg("--file-root")
        .arg(&root)
        .arg("--record")
        .arg(&recording)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"read\n").unwrap();
    let original = child.wait_with_output().unwrap();
    assert!(
        original.status.success(),
        "{}",
        String::from_utf8_lossy(&original.stderr)
    );
    let original_bytes = std::fs::read(&recording).unwrap();
    let rejected = rastok()
        .arg("run")
        .arg(&source)
        .arg("--record")
        .arg(&recording)
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert_eq!(
        std::fs::read(&recording).unwrap(),
        original_bytes,
        "existing evidence is never overwritten"
    );
    std::fs::remove_file(&source).unwrap();
    std::fs::remove_file(&artifact).unwrap();
    let replay = rastok()
        .arg("replay")
        .arg(&recording)
        .env("PATH", "")
        .output()
        .unwrap();
    assert!(
        replay.status.success(),
        "{}",
        String::from_utf8_lossy(&replay.stderr)
    );
    assert_eq!(original.stdout, b"original world\n");
    assert_eq!(replay.stdout, b"original world\n");
    let captured = rastok::recording::Recording::read(&recording).unwrap();
    assert!(captured.finished());
    let seal = rastok::golden::project(captured.records()).seal_hex();
    assert!(String::from_utf8_lossy(&original.stderr).contains(&seal));
    assert!(String::from_utf8_lossy(&replay.stderr).contains(&seal));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(&recording).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn retry_is_public_in_simulation_and_real_recording_without_recalling_the_world() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ui-retry.rkg");
    let simulated = rastok().arg("simulate").arg(&fixture).output().unwrap();
    assert!(simulated.status.success(), "{simulated:?}");
    assert!(String::from_utf8_lossy(&simulated.stdout).contains("PASS retained.second_attempt"));

    let root = std::env::temp_dir().join(format!("rastok-cli-retry-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let source = root.join("retry.rkg");
    let recording = root.join("retry.rkr");
    let missing = root.join("unavailable-child");
    std::fs::write(
        &source,
        format!(
            r#"
graph app : App {{
  input in: string
  output exit: variant
  connector call : Process + Retry {{
    command = {:?}; codec = lines; behavior = deterministic
    timeout = duration("1s")
    Retry.attempts = 2; Retry.on = [SpawnFailed]
    Retry.delay = {{ kind = fixed; after = duration("1ms") }}
  }}
  in -> call
  call.out -> nothing; call.err -> nothing; call.exit -> exit
}}
"#,
            missing.to_string_lossy()
        ),
    )
    .unwrap();
    let mut child = rastok()
        .arg("run")
        .arg(&source)
        .arg("--record")
        .arg(&recording)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"same request\n")
        .unwrap();
    // EOF requests Closing. Keep admission open until final publication;
    // otherwise the already-admitted request correctly drains as one Call.
    let stdout = child.stdout.take().unwrap();
    let (sent, received) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        use std::io::BufRead as _;
        let mut stdout = std::io::BufReader::new(stdout);
        let mut line = String::new();
        let result = stdout.read_line(&mut line);
        let _ = sent.send((result, line));
    });
    let first = received.recv_timeout(std::time::Duration::from_secs(30));
    if first.is_err() {
        let _ = child.kill();
    }
    let (read, output) = first.expect("bounded Retry publishes its terminal");
    assert!(
        read.unwrap() > 0,
        "the graph publishes a final output before Closing"
    );
    reader.join().unwrap();
    drop(child.stdin.take());
    let original = child.wait_with_output().unwrap();
    assert!(original.status.success(), "{original:?}");
    let captured = rastok::recording::Recording::read(&recording).unwrap();
    assert!(captured.finished());
    use rastok::journal::{CallStatus, EgressRecord, Record, retry_protocol::Fact};
    assert_eq!(
        captured
            .records()
            .iter()
            .filter(|record| matches!(record,
        Record::Egress(EgressRecord::Call(call)) if call.status == CallStatus::Open))
            .count(),
        2
    );
    let facts: Vec<_> = captured
        .records()
        .iter()
        .filter_map(|record| match record {
            Record::Transaction(tx) => tx.retry_record.as_ref(),
            _ => None,
        })
        .flat_map(|packet| &packet.facts)
        .collect();
    assert_eq!(
        facts
            .iter()
            .filter(|fact| matches!(fact, Fact::Held(_)))
            .count(),
        1
    );
    assert_eq!(
        facts
            .iter()
            .filter(|fact| matches!(fact, Fact::Consumed(_)))
            .count(),
        1
    );
    assert_eq!(
        facts
            .iter()
            .filter(|fact| matches!(fact, Fact::Published(_)))
            .count(),
        1
    );
    std::fs::remove_file(&source).unwrap();
    let replay = rastok()
        .arg("replay")
        .arg(&recording)
        .env("PATH", "")
        .output()
        .unwrap();
    assert!(replay.status.success(), "{replay:?}");
    assert_eq!(replay.stdout, output.as_bytes());
    let seal = rastok::golden::project(captured.records()).seal_hex();
    assert!(String::from_utf8_lossy(&replay.stderr).contains(&seal));
    assert!(!missing.exists());
    std::fs::remove_file(&recording).unwrap();
    std::fs::remove_dir(&root).unwrap();
}

#[test]
fn the_gallery_file_pipeline_replaces_once_and_replay_does_not_touch_the_world() {
    let root = std::env::temp_dir().join(format!("rastok-gallery-file-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let recording = root.join("copy.rkr");
    std::fs::write(root.join("input.txt"), b"alpha\nbeta\n").unwrap();
    let mut child = rastok()
        .arg("run")
        .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/file-pipeline.rkg"))
        .arg("--file-root")
        .arg(&root)
        .arg("--record")
        .arg(&recording)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"input.txt\n")
        .unwrap();
    let original = child.wait_with_output().unwrap();
    assert!(original.status.success(), "{original:?}");
    assert_eq!(
        std::fs::read(root.join("copy.txt")).unwrap(),
        b"alpha\nbeta\n"
    );
    std::fs::write(root.join("input.txt"), b"changed world").unwrap();
    std::fs::write(root.join("copy.txt"), b"do not overwrite").unwrap();
    let replayed = rastok()
        .arg("replay")
        .arg(&recording)
        .env("PATH", "")
        .output()
        .unwrap();
    assert!(replayed.status.success(), "{replayed:?}");
    assert_eq!(original.stdout, b"bytes_read: 11\n");
    assert_eq!(original.stdout, replayed.stdout);
    assert_eq!(
        std::fs::read(root.join("input.txt")).unwrap(),
        b"changed world"
    );
    assert_eq!(
        std::fs::read(root.join("copy.txt")).unwrap(),
        b"do not overwrite"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn recording_personal_data_refuses_before_creating_a_file() {
    let root =
        std::env::temp_dir().join(format!("rastok-cli-record-personal-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let source = root.join("personal.rkg");
    let recording = root.join("forbidden.rkr");
    std::fs::write(
        &source,
        "graph g : App { input in: string @personal ; output out: string @personal ; in -> out }",
    )
    .unwrap();
    let output = rastok()
        .arg("run")
        .arg(&source)
        .arg("--record")
        .arg(&recording)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("persistent retention/erasure"));
    assert!(!recording.exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(feature = "hosted-http12")]
#[test]
fn run_polls_an_inbound_http_server_without_a_stdin_submission() {
    use std::io::Read as _;

    let _network_guard = LIVE_NETWORK_CLI_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let reserved = std::net::TcpListener::bind("127.0.0.1:0").expect("a local port is available");
    let address = reserved
        .local_addr()
        .expect("the local port has an address");
    drop(reserved);
    let root = std::env::temp_dir().join(format!("rastok-cli-http-server-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("the HTTP CLI fixture directory is writable");
    let source = root.join("server.rkg");
    std::fs::write(
        &source,
        format!(
            r#"graph http_cli : App {{
  connector server : HttpServer {{
    listen = "{address}"
    codec = string
    versions = ["http/1.1"]
  }}
  server -> out
  server.exit -> nothing
}}
"#,
        ),
    )
    .expect("the HTTP CLI source writes");
    // Validate the fixture before timing its I/O boundary. Cold executable
    // loading is not an HTTP response/handshake budget.
    let checked = rastok().arg("check").arg(&source).output().unwrap();
    assert!(checked.status.success(), "{checked:?}");
    let mut child = rastok()
        .arg("run")
        .arg(&source)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the hosted binary starts");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut stream = loop {
        match std::net::TcpStream::connect(address) {
            Ok(stream) => break stream,
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => panic!("the standalone HttpServer never started: {error}"),
        }
    };
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .expect("the client read is bounded");
    stream
        .write_all(
            b"POST / HTTP/1.1\r\nHost: localhost\r\nContent-Type: text/plain\r\nContent-Length: 4\r\nConnection: close\r\n\r\nping",
        )
        .expect("the HTTP request writes");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .expect("the committed acknowledgement returns");
    assert!(
        response.starts_with(b"HTTP/1.1 202"),
        "unexpected standalone response: {:?}",
        String::from_utf8_lossy(&response)
    );
    child.kill().expect("the long-lived server can be stopped");
    let _ = child.wait();
    std::fs::remove_dir_all(root).expect("the HTTP CLI fixture is removable");
}

#[cfg(feature = "hosted-websocket")]
#[test]
fn run_composes_a_live_websocket_gateway_with_process() {
    let _network_guard = LIVE_NETWORK_CLI_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let reserved =
        std::net::TcpListener::bind("127.0.0.1:0").expect("a local WebSocket port is available");
    let address = reserved
        .local_addr()
        .expect("the local WebSocket port has an address");
    drop(reserved);
    let root = std::env::temp_dir().join(format!(
        "rastok-cli-websocket-gateway-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("the WebSocket fixture directory is writable");
    let source = root.join("gateway.rkg");
    std::fs::write(
        &source,
        format!(
            r#"graph websocket_cli : App {{
  connector echo : Process {{
    command = "cat"
    mode = job
    codec = lines
    timeout = duration("5s")
    max_output = "1MiB"
    idempotent = true; behavior = deterministic
  }}
  connector socket : WebSocketServer {{
    listen = "{address}"
    path = "/echo"
    codec = string
    handshake_timeout = duration("5s")
    max_message = "1MiB"
    correlate = meta.ext.session_id
    versions = ["http/1.1"]
  }}
  socket.out -> echo.in
  echo.out -> socket.in
  socket.exit -> nothing
  echo.err -> nothing
  echo.exit -> nothing
}}
"#,
        ),
    )
    .expect("the WebSocket gateway source writes");
    let checked = rastok().arg("check").arg(&source).output().unwrap();
    assert!(checked.status.success(), "{checked:?}");
    let mut child = rastok()
        .arg("run")
        .arg(&source)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the hosted binary starts");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let stream = loop {
        match std::net::TcpStream::connect(address) {
            Ok(stream) => break stream,
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => {
                let status = child.try_wait().expect("the gateway status is readable");
                if status.is_none() {
                    child.kill().expect("the late gateway can be stopped");
                }
                let output = child
                    .wait_with_output()
                    .expect("the gateway output is readable");
                panic!(
                    "the standalone WebSocketServer never started: {error}; \
                     status before cleanup: {status:?}; stderr: {}",
                    String::from_utf8_lossy(&output.stderr),
                );
            }
        }
    };
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .expect("the WebSocket peer read is bounded");
    stream
        .set_write_timeout(Some(std::time::Duration::from_secs(5)))
        .expect("the WebSocket peer write is bounded");
    let request = format!("ws://{address}/echo");
    let (mut peer, response) = match tungstenite::client::client(request, stream) {
        Ok(upgrade) => upgrade,
        Err(error) => {
            let status = child.try_wait().expect("the gateway status is readable");
            if status.is_none() {
                child.kill().expect("the failed gateway can be stopped");
            }
            let output = child
                .wait_with_output()
                .expect("the gateway output is readable");
            panic!(
                "an independent peer failed HTTP/1.1 Upgrade: {error:?}; \
                 gateway status before cleanup: {status:?}; stderr: {}",
                String::from_utf8_lossy(&output.stderr),
            );
        }
    };
    assert_eq!(
        response.status(),
        tungstenite::http::StatusCode::SWITCHING_PROTOCOLS
    );
    peer.send(tungstenite::Message::text("hello"))
        .expect("the peer sends one complete text message");
    assert_eq!(
        peer.read().expect("the gateway returns one message"),
        tungstenite::Message::text("hello")
    );
    peer.close(None).expect("the peer closes cleanly");

    child.kill().expect("the long-lived gateway can be stopped");
    let _ = child.wait();
    std::fs::remove_dir_all(root).expect("the WebSocket fixture is removable");
}

#[test]
fn simulate_runs_the_lab_and_reports_every_scenario() {
    let output = rastok()
        .arg("simulate")
        .arg(example())
        .output()
        .expect("the binary runs");
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("PASS smoke.roundtrip"), "{stdout}");
    assert!(stdout.contains("PASS smoke.silence_expires"), "{stdout}");
    assert!(stdout.contains("3 scenario(s), 0 failed"), "{stdout}");
}

#[test]
fn simulate_resolves_boot_refs_from_a_profile_without_cli_secret_values() {
    let root = std::env::temp_dir().join(format!(
        "rastok-cli-deployment-profile-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("the deployment fixture directory is writable");
    let source = root.join("app.rkg");
    let profile = root.join("deployment.json");
    std::fs::write(
        &source,
        r#"graph deployed : App {
  connector client : HttpClient {
    url = env("SERVICE_URL")
    auth_bearer = secret("providers/http/token")
    method = "POST"
    timeout = duration("1s")
    codec = string
    idempotent = true; behavior = deterministic
  }
  in -> client -> out
  client.exit -> nothing
}
lab deployed {
  simulation boot {
    mock client {
      on in {
        out = "ok"
        exit = Completed { status = 200 }
      }
    }
    scenario configured {
      app.in = "request"
      expect app.out where data == "ok"
    }
  }
}
"#,
    )
    .expect("the deployment graph writes");
    std::fs::write(
        &profile,
        r#"{
  "environment":[{"name":"SERVICE_URL","value":"https://example.test"}],
  "secrets":[{
    "reference":"providers/http/token",
    "environment":"RASTOK_TEST_API_TOKEN",
    "version":"v1"
  }]
}"#,
    )
    .expect("the deployment profile writes");

    let output = rastok()
        .arg("simulate")
        .arg(&source)
        .arg("--deployment")
        .arg(&profile)
        .env("RASTOK_TEST_API_TOKEN", "physical-cli-secret")
        .env("RASTOK_TEST_API_TOKEN_VERSION", "v1")
        .output()
        .expect("the binary runs with an out-of-band secret");
    assert!(output.status.success(), "{output:?}");
    let inspected = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(inspected.contains("PASS boot.configured"), "{inspected}");
    assert!(!inspected.contains("physical-cli-secret"));
    std::fs::remove_dir_all(root).expect("the deployment fixture is removable");
}

#[test]
fn a_missing_secret_environment_value_is_not_a_version_mismatch() {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/alpha_0_1_1");
    let missing = "secret `AGENT_TOKEN`: the environment variable `R139_TOKEN` named by the deployment profile is not set";
    let mismatch = "secret `AGENT_TOKEN` did not match its attested version";
    for (material, version, expected) in [
        (None, None, missing),
        (None, Some("fixture-v1"), missing),
        (Some("lab-only-not-a-credential"), None, mismatch),
        (
            Some("lab-only-not-a-credential"),
            Some("wrong-version"),
            mismatch,
        ),
    ] {
        let mut command = rastok();
        command
            .current_dir(&fixtures)
            .args([
                "simulate",
                "R-139-secret-and-fake.rkg",
                "--deployment",
                "R-139-secret-and-fake.deployment.json",
            ])
            .env_remove("R139_TOKEN")
            .env_remove("R139_TOKEN_VERSION");
        if let Some(material) = material {
            command.env("R139_TOKEN", material);
        }
        if let Some(version) = version {
            command.env("R139_TOKEN_VERSION", version);
        }
        let output = command
            .output()
            .expect("the deployment refusal is reported");
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr).trim(),
            format!("error: {expected}")
        );
    }
}

#[test]
fn simulate_explains_the_authored_assertion_and_its_exact_window() {
    let root = std::env::temp_dir().join(format!("rastok-assertion-report-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let created = rastok()
        .current_dir(&root)
        .args(["new", "hello"])
        .output()
        .unwrap();
    assert!(created.status.success());
    let path = root.join("hello.rkg");
    let source = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        source.replace("app.in = \"world\"", "app.in = \"monde\""),
    )
    .unwrap();
    let output = rastok().arg("simulate").arg(&path).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("FAIL hello.roundtrip_greeting"), "{stdout}");
    assert!(
        stdout.contains("expect app.out == \"Hello, world\"  (hello.rkg:17)"),
        "{stdout}"
    );
    assert!(
        stdout.contains("observed app.out: \"Hello, monde\""),
        "{stdout}"
    );
    assert!(
        stdout.contains("expected 1 matching delivery on app.out, but observed 0"),
        "{stdout}"
    );
    assert!(!stdout.contains("Boundary(Port"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn simulate_assertion_reports_cover_quantifiers_and_empty_windows() {
    let root = std::env::temp_dir().join(format!(
        "rastok-assertion-quantifiers-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("quantifiers.rkg");
    for (expectation, verdict) in [
        (
            "expect 2 app.out",
            "expected 2 matching deliveries on app.out, but observed 1",
        ),
        (
            "expect 0 app.out",
            "expected no deliveries on app.out, but observed 1",
        ),
        (
            "expect app.out == \"other\"",
            "expected 1 matching delivery on app.out, but observed 0",
        ),
        (
            "expect 2 app.out == \"current\"",
            "expected 2 matching deliveries on app.out, but observed 1",
        ),
        (
            "expect 0 app.out where data == \"current\"",
            "count 1, expected 0",
        ),
        (
            "expect 2 app.out where data == \"current\"",
            "count 1, expected 2",
        ),
        (
            "expect app.out == nothing",
            "expected no deliveries on app.out, but observed 1",
        ),
        (
            "expect app.out where data == \"other\"",
            "count 0, expected 1",
        ),
    ] {
        let source = format!(
            "graph demo : App {{ input in: string; output out: string; in -> out }}\nlab demo {{ simulation s {{ scenario check {{\napp.in = \"first\"\nexpect app.out\napp.in = \"current\"\n{expectation}\n}} }} }}\n"
        );
        std::fs::write(&path, source).unwrap();
        let output = rastok().arg("simulate").arg(&path).output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains(&format!("{expectation}  (quantifiers.rkg:6)")),
            "{stdout}"
        );
        assert!(stdout.contains("observed app.out: \"current\""), "{stdout}");
        assert!(
            !stdout.contains("\"first\""),
            "the previous window is excluded: {stdout}"
        );
        assert!(stdout.contains(verdict), "{stdout}");
    }
    std::fs::write(&path, "graph demo : App { input in: string; output out: string; in -> out }\nlab demo { simulation s { scenario check { expect app.out } } }").unwrap();
    let output = rastok().arg("simulate").arg(&path).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stdout).contains("nothing observed"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn simulate_assertion_reports_never_print_classified_data_or_predicates() {
    let path = std::env::temp_dir().join(format!(
        "rastok-classified-assertion-{}.rkg",
        std::process::id()
    ));
    std::fs::write(
        &path,
        r#"
type Protected = struct { value: int @sensitive(level = Restricted) }
graph hidden : App { input in: Protected; output out: Protected; in -> out }
lab hidden { simulation s { scenario check {
  app.in = { value = 1234567 }
  expect app.out where data.value == 7654321
} } }
"#,
    )
    .unwrap();
    let output = rastok().arg("simulate").arg(&path).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let visible = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        visible.contains("Assertion evidence is redacted"),
        "{visible}"
    );
    assert!(!visible.contains("1234567"));
    assert!(!visible.contains("7654321"));
    assert!(!visible.contains("where data.value"));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn simulate_fails_loudly_on_a_broken_expectation() {
    let source = std::fs::read_to_string(example()).expect("the example reads");
    let path = std::env::temp_dir().join("rastok-cli-evidence-broken.rkg");
    std::fs::write(
        &path,
        source.replace("expect app.out == \"hello\"", "expect app.out == \"other\""),
    )
    .expect("a writable temp dir");
    let output = rastok()
        .arg("simulate")
        .arg(&path)
        .output()
        .expect("the binary runs");
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("FAIL smoke.roundtrip"), "{stdout}");
    assert!(
        stdout.contains("expect app.out"),
        "the source names it: {stdout}"
    );
}

#[test]
fn simulate_saves_then_compares_reference_traces() {
    let dir = std::env::temp_dir().join(format!("rastok-cli-golden-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // Save the new reference traces, then compare without writing.
    let output = rastok()
        .args(["simulate"])
        .arg(example())
        .args(["--save"])
        .arg(&dir)
        .output()
        .expect("the binary runs");
    assert!(output.status.success(), "{output:?}");
    assert!(dir.join("smoke.roundtrip.rkc").exists());
    let mut names = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(
        names,
        [
            std::ffi::OsString::from("smoke.filtered.rkc"),
            std::ffi::OsString::from("smoke.roundtrip.rkc"),
            std::ffi::OsString::from("smoke.silence_expires.rkc"),
        ],
    );
    let path = dir.join("smoke.roundtrip.rkc");
    let stored = std::fs::read_to_string(&path).expect("the saved trace");
    let output = rastok()
        .args(["simulate"])
        .arg(example())
        .args(["--compare"])
        .arg(&dir)
        .output()
        .expect("the binary runs");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), stored);
    // A changed reference is named, not hex-dumped or overwritten.
    let changed = stored.replace("68656c6c6f", "6f74686572");
    std::fs::write(&path, &changed).expect("the alteration");
    let output = rastok()
        .args(["simulate"])
        .arg(example())
        .args(["--compare"])
        .arg(&dir)
        .output()
        .expect("the binary runs");
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("FAIL smoke.roundtrip"), "{stdout}");
    assert!(stdout.contains("golden divergence"), "{stdout}");
    assert!(!stdout.contains('—'), "{stdout}");
    assert!(
        stdout.contains("expected \"other\"; got \"hello\""),
        "{stdout}"
    );
    assert!(stdout.contains("cause: INGRESS"), "{stdout}");
    assert!(stdout.contains("sequence 0"), "{stdout}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), changed);
    assert!(
        stdout.contains("data(5)"),
        "the diff names the key: {stdout}"
    );
    for malformed in ["a\n", "€1\n", "zz\n"] {
        std::fs::write(&path, malformed).expect("malformed golden probe");
        let output = rastok()
            .arg("simulate")
            .arg(example())
            .arg("--compare")
            .arg(&dir)
            .output()
            .expect("the binary runs");
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout)
                .contains("the stored golden is unreadable by this build"),
            "malformed hexadecimal refuses without a parsing panic: {output:?}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), malformed);
    }
    let saved_again = rastok()
        .arg("simulate")
        .arg(example())
        .arg("--save")
        .arg(&dir)
        .output()
        .expect("the binary runs");
    assert!(saved_again.status.success(), "{saved_again:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), stored);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn golden_options_require_a_directory_and_are_exclusive() {
    for (options, message) in [
        (vec!["--compare"], "--compare requires a directory"),
        (vec!["--save"], "--save requires a directory"),
        (vec!["--compare", "--ui"], "--compare requires a directory"),
        (vec!["--save", "--ui"], "--save requires a directory"),
        (vec!["--compare", ""], "--compare requires a directory"),
        (vec!["--save", ""], "--save requires a directory"),
        (vec!["--compare", "a", "--save", "b"], "choose exactly one"),
        (vec!["--save", "a", "--compare", "b"], "choose exactly one"),
        (
            vec!["--compare", "a", "--compare", "b"],
            "choose exactly one",
        ),
        (vec!["--save", "a", "--save", "b"], "choose exactly one"),
    ] {
        let output = rastok()
            .arg("simulate")
            .arg(example())
            .args(&options)
            .output()
            .expect("the binary runs");
        assert_eq!(output.status.code(), Some(2), "{options:?}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(message), "{options:?}: {stderr}");
        assert!(output.stdout.is_empty(), "no scenario runs: {output:?}");
    }
}

#[test]
fn comparing_missing_references_does_not_create_them() {
    let dir = std::env::temp_dir().join(format!("rastok-missing-golden-{}", std::process::id()));
    assert!(!dir.exists());
    let output = rastok()
        .arg("simulate")
        .arg(example())
        .arg("--compare")
        .arg(&dir)
        .output()
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("save references with --save"), "{stdout}");
    assert!(!dir.exists());
}

#[test]
fn simulation_rejects_removed_golden_options_without_running() {
    for option in ["--golden", "--bless"] {
        let output = rastok()
            .arg("simulate")
            .arg(example())
            .arg(option)
            .output()
            .expect("the binary runs");
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("unknown simulate option"), "{stderr}");
        assert!(
            stderr.contains("--compare <dir> | --save <dir>"),
            "{stderr}"
        );
        assert!(output.stdout.is_empty(), "{output:?}");
    }
}

#[test]
fn resolve_openapi_updates_and_checks_one_generated_project_source() {
    let root = std::env::temp_dir().join(format!("rastok-cli-openapi-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("the project root is writable");
    std::fs::write(
        root.join("app.rkg"),
        r#"graph api : App {
  connector payment : HttpClient {
    url = "https://api.example.test/payments"
    method = "POST"
    timeout = duration("1s")
    codec = json
    idempotent = true
    behavior = deterministic
  }
}"#,
    )
    .expect("the Rastok source writes");
    std::fs::write(
        root.join("openapi.yaml"),
        r#"openapi: 3.1.0
paths:
  /payments:
    post:
      responses: {}
components:
  schemas:
    Payment:
      type: object
      additionalProperties: false
      required: [id]
      properties:
        id: { type: string, format: uuid }
"#,
    )
    .expect("the OpenAPI source writes");

    let output = rastok()
        .arg("--resolve-open-api")
        .arg(&root)
        .output()
        .expect("the resolver runs");
    assert!(output.status.success(), "{output:?}");
    assert!(root.join("openapi.generated.rkg").exists());

    let checked = rastok()
        .arg("--resolve-open-api")
        .arg(&root)
        .arg("--check")
        .output()
        .expect("check mode runs");
    assert!(checked.status.success(), "{checked:?}");
    std::fs::remove_dir_all(root).expect("the project root is removable");
}

#[test]
fn connectors_describes_capabilities_without_a_program_or_driver_start() {
    let machine = rastok().args(["connectors", "--json"]).output().unwrap();
    assert!(machine.status.success(), "{machine:?}");
    let view: serde_json::Value = serde_json::from_slice(&machine.stdout).unwrap();
    let contracts = view["contracts"].as_array().unwrap();
    assert!(contracts.iter().any(|contract| contract["name"] == "File"));
    assert!(
        contracts
            .iter()
            .any(|contract| contract["name"] == "Process")
    );
    assert_eq!(
        view["scope"],
        "compiled capabilities, not a deployment or a live probe"
    );

    let human = rastok().arg("connectors").output().unwrap();
    assert!(human.status.success(), "{human:?}");
    let output = String::from_utf8(human.stdout).unwrap();
    assert!(output.contains("Standard Connectors"));
    assert!(output.contains("Lab bindings"));
    assert!(output.contains("--file-root"));

    let invalid = rastok().args(["connectors", "--unknown"]).output().unwrap();
    assert_eq!(invalid.status.code(), Some(2));
    assert!(
        String::from_utf8(invalid.stderr)
            .unwrap()
            .contains("usage: rastok connectors [--json]")
    );
}
