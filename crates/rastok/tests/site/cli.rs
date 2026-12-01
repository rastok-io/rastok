//! Exercise the source fragments printed on the public pages with the CLI.

use super::root;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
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
            operator inspect {{ input in: variant; output out: bool; on in {{ out = {code} }} }}
            in -> peer; peer.out -> inspect -> out; peer.exit -> nothing }}
          lab rules {{ mock peer {{ on in {{ out = {{ id = "r1" }}; exit = Completed {{ status = 200 }} }} }}
            scenario decoded {{ app.in = {{ id = "r1" }}
              expect app.out == true }} }}"#,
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
