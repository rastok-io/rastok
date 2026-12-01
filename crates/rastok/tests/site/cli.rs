//! Exercise the source fragments printed on the public pages with the CLI.

use super::root;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("rastok-public-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => panic!("create scratch directory: {e}"),
            }
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_rastok"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn page(path: &str) -> String {
    fs::read_to_string(root().join(path)).unwrap()
}

fn quoted(doc: &str, result: &[u8]) {
    let text = std::str::from_utf8(result).unwrap();
    assert!(
        doc.contains(&format!("```text\n{text}```")),
        "missing transcript:\n{text}"
    );
}

#[test]
fn the_starter_and_migration_transcripts_come_from_the_cli() {
    let s = Scratch::new();
    let created = s.run(&["new", "hello"]);
    assert!(
        created.status.success() && created.stderr.is_empty(),
        "{created:?}"
    );
    let source = fs::read_to_string(s.0.join("hello.rkg")).unwrap();
    let readme = page("README.md");
    for (doc, language) in [
        (&readme, "rastok"),
        (&page("docs/site/getting-started.md"), "rkg"),
    ] {
        assert!(doc.contains(&format!("```{language}\n{source}```")));
    }
    let mut session = String::new();
    for action in ["check", "simulate"] {
        let result = s.run(&[action, "hello.rkg"]);
        assert!(
            result.status.success() && result.stderr.is_empty(),
            "{result:?}"
        );
        session.push_str(&format!(
            "$ rastok {action} hello.rkg\n{}",
            std::str::from_utf8(&result.stdout).unwrap()
        ));
    }
    assert!(readme.contains(&session), "{session}");
    let migration = page("docs/site/migration.md");
    let labels = migration
        .split_once("```rkg\ngraph labels")
        .unwrap()
        .1
        .split_once("\n```")
        .unwrap()
        .0;
    fs::write(s.0.join("labels.rkg"), format!("graph labels{labels}\n")).unwrap();
    let result = s.run(&["simulate", "labels.rkg"]);
    assert!(
        result.status.success() && result.stderr.is_empty(),
        "{result:?}"
    );
    quoted(&migration, &result.stdout);
}

#[test]
fn the_delay_spelling_belongs_to_retry_and_loop_not_lifetime() {
    let s = Scratch::new();
    let retry = page("examples/keyed-retry.rkg");
    let chapter = page("docs/site/guide/07-loops-and-retries.md");
    let fixed = "kind = fixed; after = duration(\"1s\")";
    assert!(retry.contains(&format!("Retry.delay = {{ {fixed} }}")));
    assert!(chapter.contains(&format!("Retry.delay = {{ {fixed} }}")));
    assert!(chapter.contains(&format!("Loop.delay = {{ {fixed} }}")));
    let loop_source = page("examples/countdown.rkg").replace(
        "Loop.measure = Loop.state.data",
        &format!("Loop.measure = Loop.state.data\n    Loop.delay = {{ {fixed} }}"),
    );
    for graph in [retry.clone(), loop_source] {
        fs::write(s.0.join("delay.rkg"), graph).unwrap();
        let result = s.run(&["check", "delay.rkg"]);
        assert!(
            result.status.success() && result.stderr.is_empty(),
            "{result:?}"
        );
    }
    let wrong = retry.replace("kind = idle; max = duration(\"10s\")", fixed);
    assert_ne!(retry, wrong);
    fs::write(s.0.join("delay.rkg"), wrong).unwrap();
    assert!(!s.run(&["check", "delay.rkg"]).status.success());
}

#[test]
fn the_whitepaper_operators_handle_missing_map_keys() {
    let book = page("WHITEPAPER.md");
    let s = Scratch::new();
    for (name, boundary, wiring, scenario) in [
        (
            "pricing",
            "input in: struct { tenant: string, new_tier: string }; output out: struct { tenant: string, new_tier: string }",
            "in -> pricing.upgrade; pricing.out -> out",
            r#"app.in = { tenant = "local", new_tier = "pro" }
            expect app.out where meta.app.price == 99
            app.in = { tenant = "local", new_tier = "unknown" }
            expect app.out where meta.app.price == 0"#,
        ),
        (
            "settings",
            "input admin: map<string,int>; input read: bool; output changed: struct { rate_limit: int }; output current: struct { rate_limit: int }",
            "admin -> settings.admin; read -> settings.read; settings.changed -> changed; settings.current -> current",
            r#"app.admin = {:}
            expect app.changed == { rate_limit = 100 }
            app.admin = {"rate_limit": 42}
            expect app.changed == { rate_limit = 42 }
            app.read = true
            expect app.current == { rate_limit = 42 }"#,
        ),
    ] {
        let start = format!("operator {name} {{");
        let body = book
            .split_once(&start)
            .unwrap()
            .1
            .split_once("\n```")
            .unwrap()
            .0;
        let source = format!(
            "graph demo : App {{ {boundary}\n{start}{body}\n{wiring} }}\nlab book {{ scenario optional {{ {scenario} }} }}"
        );
        fs::write(s.0.join("book.rkg"), source).unwrap();
        let result = s.run(&["simulate", "book.rkg"]);
        assert!(
            result.status.success() && result.stderr.is_empty(),
            "{name}: {result:?}"
        );
        assert_eq!(
            result.stdout,
            b"PASS book.optional\n1 scenario(s), 0 failed\n"
        );
    }
}

#[test]
fn the_remaining_gallery_commands_quote_their_output() {
    let s = Scratch::new();
    fs::create_dir(s.0.join("examples")).unwrap();
    let countdown = page("examples/countdown.rkg")
        .replace("Loop.measure = Loop.state.data", "Loop.measure = 3");
    fs::write(s.0.join("examples/countdown.rkg"), countdown).unwrap();
    let refused = s.run(&["check", "examples/countdown.rkg"]);
    assert_eq!(refused.status.code(), Some(1));
    quoted(&page("docs/site/examples/07-countdown.md"), &refused.stderr);
    let webhook =
        page("examples/webhook-to-partner.rkg").replace("Retry.attempts = 2", "Retry.attempts = 5");
    fs::write(s.0.join("examples/webhook-to-partner.rkg"), webhook).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_rastok"))
        .current_dir(&s.0)
        .args([
            "simulate",
            "examples/webhook-to-partner.rkg",
            "--deployment",
        ])
        .arg(root().join("examples/webhook-to-partner.deployment.json"))
        .env("RASTOK_SHOWCASE_PARTNER_TOKEN", "lab-only-not-a-credential")
        .env("RASTOK_SHOWCASE_PARTNER_TOKEN_VERSION", "fixture-v1")
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(1));
    assert!(run.stderr.is_empty(), "{run:?}");
    quoted(
        &page("docs/site/examples/04-webhook-to-partner.md"),
        &run.stdout,
    );
    let chat = Command::new(env!("CARGO_BIN_EXE_rastok"))
        .current_dir(root())
        .args(["simulate", "examples/agent-chat.rkg"])
        .output()
        .unwrap();
    // The Lab has no WebSocket Session mock. This does not start a service.
    assert!(chat.status.success(), "{chat:?}");
    quoted(
        &page("docs/site/examples/06-agent-gateway.md"),
        &chat.stdout,
    );
}

#[cfg(unix)]
#[test]
fn recorded_examples_replay_the_documented_values_without_live_io() {
    let s = Scratch::new();
    for (graph, doc, input, file) in [
        ("echo", "01-echo", "hello\n", "echo.rkr"),
        (
            "file-pipeline",
            "02-file-pipeline",
            "input.txt\n",
            "copy.rkr",
        ),
    ] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_rastok"));
        cmd.current_dir(&s.0)
            .arg("run")
            .arg(root().join(format!("examples/{graph}.rkg")))
            .args(["--record", file]);
        if graph == "file-pipeline" {
            fs::write(s.0.join("input.txt"), b"alpha\nbeta\n").unwrap();
            cmd.arg("--file-root").arg(&s.0);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let live = child.wait_with_output().unwrap();
        assert!(live.status.success(), "{live:?}");
        if graph == "file-pipeline" {
            assert_eq!(fs::read(s.0.join("copy.txt")).unwrap(), b"alpha\nbeta\n");
            fs::write(s.0.join("input.txt"), b"changed after recording\n").unwrap();
        }
        let replay = s.run(&["replay", file]);
        assert!(replay.status.success(), "{replay:?}");
        assert_eq!(live.stdout, replay.stdout);
        let doc = page(&format!("docs/site/examples/{doc}.md"));
        // A recording seal belongs to this run. Compare the real run and replay
        // first, then check both published transcripts with only that seal replaced.
        let summary = std::str::from_utf8(&live.stderr).unwrap();
        let seal = summary.trim_end().split_once(" · seal ").unwrap().1;
        let printed = doc
            .split_once(" · seal ")
            .unwrap()
            .1
            .split_whitespace()
            .next()
            .unwrap();
        for value in [seal, printed] {
            assert_eq!(value.len(), 64);
            assert!(value.bytes().all(|b| b.is_ascii_hexdigit()));
        }
        assert!(std::str::from_utf8(&replay.stderr).unwrap().contains(seal));
        let doc = doc.replace(printed, seal);
        quoted(&doc, &[live.stdout, live.stderr].concat());
        quoted(&doc, &[replay.stderr, replay.stdout].concat());
    }
}

fn expression(input: &str, output: &str, value: &str, expected: &str, fragment: &str) -> String {
    format!(
        r#"graph demo : App {{ input in: {input}; output out: {output}
      operator inspect {{ input in: {input}; output out: {output}; on in {{ out = {fragment} }} }}
      in -> inspect -> out
    }}
    lab rules {{ scenario result {{ app.in = {value}
              expect app.out == {expected} }} }}"#
    )
}

#[test]
fn current_benchmark_card_demonstrates_a_working_lab() {
    let readme = fs::read_to_string(root().join("bench/vibe/README.md")).unwrap();
    let card = readme
        .split_once("[language card v6](")
        .unwrap()
        .1
        .split_once(')')
        .unwrap()
        .0;
    let source = fs::read_to_string(root().join("bench/vibe").join(card)).unwrap();
    let program = source
        .split_once("```rkg\n")
        .unwrap()
        .1
        .split_once("\n```")
        .unwrap()
        .0;
    let scratch = Scratch::new();
    fs::write(scratch.0.join("relay.rkg"), program).unwrap();
    let output = scratch.run(&["simulate", "relay.rkg"]);
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    assert_eq!(
        output.stdout,
        b"PASS smoke.roundtrip\n1 scenario(s), 0 failed\n"
    );
}

const HTTP: &str = r#"connector peer : HttpClient { url = "https://peer.example.test/"; codec = string; timeout = duration("1s"); behavior = deterministic }"#;

fn authoring_program(rule: &str, code: &str) -> String {
    match rule {
        "Render an integer" => expression("int", "string", "7", r#""7""#, code),
        "Narrow a uint to int" => expression("uint", "int", "7u", "7", code),
        "Read an array" => expression("array<string>", "string", "[]", r#""none""#, code),
        "Read a map field" => expression("map<string,string>", "string", "{:}", r#""none""#, code),
        "Test array membership" => expression("array<string>", "bool", r#"["red"]"#, "true", code),
        "Test a map key" => expression("map<string,int>", "bool", r#"{"id": 1}"#, "true", code),
        "Build an array" => expression("bool", "array<string>", "true", r#"["a", "b"]"#, code),
        "Test a string" => expression("string", "bool", r#""abc""#, "true", code),
        "Initialize state" => format!(
            r#"graph demo : App {{ input in: string; output out: string
          operator remember {{ input in: string; output out: string; {code}
            on in {{ out = last; last = data }} }}
          in -> remember -> out }}
          lab rules {{ scenario initial {{ app.in = "next"
              expect app.out == "" }} }}"#
        ),
        "Read a schemaless JSON object" => format!(
            r#"type Receipt = struct {{ id: string }}
          graph demo : App {{ input in: Receipt; output out: bool
            {}
            operator inspect {{ input in: variant; output out: bool; on in {{ {code} }} }}
            in -> peer; peer.out -> inspect -> out; peer.exit -> nothing }}
          lab rules {{ mock peer {{
              on in where data is Receipt && data.id == "r1" {{ out = {{ id = "r1" }}; exit = Completed {{ status = 200 }} }}
              on in {{ out = {{ other = "no id" }}; exit = Completed {{ status = 200 }} }}
            }}
            scenario decoded {{ app.in = {{ id = "r1" }}
              expect app.out == true
              app.in = {{ id = "missing" }}
              expect app.out == false }} }}"#,
            HTTP.replace("codec = string", "codec = json")
        ),
        "Choose when a key expires" => format!(
            r#"graph demo : App {{ input in: string; output out: string
          operator owner {{ input in: string; output out: string; {code}
          on in {{ out = data }} }} in -> owner -> out }}
          lab rules {{ scenario owned {{ app.in = "key"
              expect app.out == "key" }} }}"#
        ),
        "Close an outbound Call" => format!(
            r#"graph demo : App {{ input in: string; {code}
          {HTTP} in -> peer; peer.out -> nothing; peer.exit -> nothing }}
          lab rules {{ mock peer {{ on in {{ exit = Completed {{ status = 204 }} }} }}
            scenario closed {{ app.in = "request"
              expect peer.exit == Completed {{ status = 204 }} }} }}"#
        ),
        "Discard a lost answer" => format!(
            r#"graph demo : App {{ input in: string; output out: string
          {HTTP}
          operator settle {{ input in: HttpClientExit; output out: string
            on in match {{ data is Completed => out = "ok"; {code} }} }}
          in -> peer; peer.out -> nothing; peer.exit -> settle -> out }}
          lab rules {{ mock peer {{ on in {{ exit = TimeoutExpired {{}} }} }}
            scenario lost {{ app.in = "request"
              expect app.out == nothing }} }}"#
        ),
        "Mock HTTP 204" | "Mock HTTP 205" | "Describe a codec refusal" => format!(
            r#"graph demo : App {{ input in: string; {HTTP}
          in -> peer; peer.out -> nothing; peer.exit -> nothing }}
          lab rules {{ mock peer {{ on in {{ {code} }} }}
            scenario reply {{ app.in = "request"
              expect peer.exit
              expect peer.out == nothing }} }}"#
        ),
        _ => panic!("add an executable context for the published rule: {rule}"),
    }
}

#[test]
fn every_authoring_pair_is_checked_as_printed() {
    let page = fs::read_to_string(root().join("docs/site/reference/authoring-rules.md")).unwrap();
    let scratch = Scratch::new();
    let mut count = 0;
    for row in page.lines().filter(|row| row.starts_with("| [")) {
        let cells: Vec<_> = row.trim_matches('|').split('|').map(str::trim).collect();
        let [link, bad, good, diagnostic] = cells.as_slice() else {
            panic!("invalid rule: {row}")
        };
        let rule = link.strip_prefix('[').unwrap().split_once("](").unwrap().0;
        let expected = diagnostic.trim_matches('`');
        for (fragment, clean) in [(bad, false), (good, true)] {
            let program = authoring_program(rule, fragment.trim_matches('`'));
            fs::write(scratch.0.join("rule.rkg"), program).unwrap();
            let result = scratch.run(&["check", "rule.rkg"]);
            let stderr = std::str::from_utf8(&result.stderr).unwrap();
            assert_eq!(
                result.status.success(),
                clean || expected.starts_with("W-"),
                "{rule}: {stderr}"
            );
            let messages = stderr
                .lines()
                .filter_map(|line| {
                    let rest = line
                        .strip_prefix("error[")
                        .or_else(|| line.strip_prefix("warning["))?;
                    Some(rest.split_once(']').unwrap().0)
                })
                .collect::<Vec<_>>();
            if clean {
                assert!(stderr.is_empty(), "{rule}: {stderr}");
                let result = scratch.run(&["simulate", "rule.rkg"]);
                assert!(result.status.success(), "{rule}: {result:?}");
                assert!(
                    String::from_utf8_lossy(&result.stdout).contains("1 scenario(s), 0 failed"),
                    "{rule}"
                );
            } else {
                assert_eq!(messages, [expected], "{rule}: {stderr}");
            }
        }
        count += 1;
    }
    assert_eq!(count, 16);
    let handler = page
        .split_once("```rkg\n")
        .unwrap()
        .1
        .split_once("\n```")
        .unwrap()
        .0;
    let graph = format!(
        r#"graph demo : App {{ input in: string; output out: string
      {HTTP}
      operator settle {{ input in: HttpClientExit; output out: string; {handler} }}
      in -> peer; peer.out -> nothing; peer.exit -> settle -> out }}
      lab rules {{ mock peer {{ on in {{ exit = TimeoutExpired {{}} }} }}
        scenario lost {{ app.in = "request"
          expect app.out == "unconfirmed" }} }}"#
    );
    fs::write(scratch.0.join("rule.rkg"), graph).unwrap();
    let named = scratch.run(&["simulate", "rule.rkg"]);
    assert!(
        named.status.success() && named.stderr.is_empty(),
        "{named:?}"
    );
}
