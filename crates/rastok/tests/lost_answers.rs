//! A wildcard on a Call terminal is advice, not a change to the executable plan.
#![allow(clippy::expect_used)]

use rastok::compiler::{Compilation, compile};
use rastok::connector::contract::ContractCatalog;
use rastok::diagnostics::Diagnostic;

const BOOK: &str = include_str!("fixtures/language_0_2/lost-answer-catchall.rkg");
const READBACK: &str = include_str!("fixtures/language_0_2/lost-answer-readback.rkg");
const LOST: &str = "BodyTooLarge|DecodeFailed|OutcomeUnknown|ProtocolFailed|TimeoutExpired";

fn checked(source: &str) -> Compilation {
    compile(
        &[source],
        &ContractCatalog::try_m0().expect("standard contracts"),
    )
    .expect("the program stays accepted")
}

fn catchalls(compiled: &Compilation) -> Vec<&Diagnostic> {
    compiled
        .warnings
        .iter()
        .filter(|w| w.code().as_str() == "W-MATCH-CATCHALL")
        .collect()
}

fn field<'a>(warning: &'a Diagnostic, key: &str) -> &'a str {
    warning
        .fields()
        .iter()
        .find(|(name, _)| *name == key)
        .expect("warning field")
        .1
        .as_str()
}

#[test]
fn a_terminal_routed_to_an_open_match_warns_at_the_authored_wildcard() {
    let compiled = checked(BOOK);
    assert_eq!(
        compiled.hash.to_string(),
        "819e1e6cdc3a63a2d70c5db13ed8986819da97acbbfdbe1dd725124fc3953d97"
    );
    let warnings = catchalls(&compiled);
    assert_eq!(warnings.len(), 1);
    let w = warnings[0];
    assert_eq!(field(w, "source"), "book.exit");
    assert_eq!(field(w, "owner"), "settle");
    assert_eq!(field(w, "case"), LOST);
    assert_eq!(&BOOK[w.spans()[0].range()], "_");
}

#[test]
fn a_route_and_a_readback_are_separate_decisions() {
    let before = checked(READBACK);
    let warnings = catchalls(&before);
    assert_eq!(warnings.len(), 2);
    for source in ["book.exit", "inspect.exit"] {
        let w = warnings
            .iter()
            .find(|w| field(w, "source") == source)
            .expect("one warning per Call");
        assert_eq!(field(w, "case"), LOST);
        assert_eq!(&READBACK[w.spans()[0].range()], "_");
    }
    let explicit = READBACK.replace(
        "_                                     -> ask_back",
        &format!("{LOST} -> ask_back"),
    );
    let middle = checked(&explicit);
    assert_eq!(middle.hash, before.hash);
    let remaining = catchalls(&middle);
    assert_eq!(remaining.len(), 1);
    assert_eq!(field(remaining[0], "owner"), "compare");
    let names = LOST
        .split('|')
        .map(|name| format!("data is {name}"))
        .collect::<Vec<_>>()
        .join(" || ");
    let both = explicit.replace("_ => {\n        out = Unconfirmed", &format!("{names} => out = Unconfirmed {{ ref = meta.app.ref as string }}\n      _ => {{\n        out = Unconfirmed"));
    let after = checked(&both);
    assert!(catchalls(&after).is_empty());
    assert_ne!(after.hash, before.hash);
}

#[test]
fn a_route_reports_only_the_lost_cases_still_in_its_remainder() {
    let one = READBACK.replace("DnsFailed | ConnectFailed | TlsFailed -> failed",
        "DnsFailed | ConnectFailed | TlsFailed | TimeoutExpired | DecodeFailed | ProtocolFailed | BodyTooLarge -> failed");
    let compiled = checked(&one);
    let warnings = catchalls(&compiled);
    let route = warnings
        .iter()
        .find(|w| field(w, "source") == "book.exit")
        .expect("route wildcard");
    assert_eq!(field(route, "case"), "OutcomeUnknown");
}

#[test]
fn closed_dispatch_and_separate_open_predicates_recognize_named_cases() {
    let closed = BOOK.replace(
        "on in match {\n      data is Completed && data.status == 201",
        "on in match data {\n      Completed",
    );
    assert_eq!(catchalls(&checked(&closed)).len(), 1);
    let closed = closed.replace(
        "_ => out = Failed",
        &format!(
            "{LOST} => out = Failed {{ ref = meta.app.ref as string }}\n      _ => out = Failed"
        ),
    );
    assert!(catchalls(&checked(&closed)).is_empty());
    let separate = LOST
        .split('|')
        .map(|name| {
            format!("data is {name} => out = Failed {{ ref = meta.app.ref as string }}\n      ")
        })
        .collect::<String>();
    let open = BOOK.replace("_ => out = Failed", &format!("{separate}_ => out = Failed"));
    assert!(catchalls(&checked(&open)).is_empty());
}

#[test]
fn no_warning_for_an_explicit_discard_a_linear_handler_or_a_second_hop() {
    let simple = BOOK.replace("book.exit -> settle", "book.exit -> nothing");
    assert!(catchalls(&checked(&simple)).is_empty());
    let relay = BOOK.replace("book.exit -> settle", "operator relay { input in: HttpClientExit; output out: HttpClientExit; on in { out = . } }\n  book.exit -> relay -> settle");
    assert!(catchalls(&checked(&relay)).is_empty());
}

#[test]
fn only_productive_reachable_wildcards_classify_a_lost_answer() {
    let all = LOST
        .split('|')
        .map(|n| format!("data is {n}"))
        .collect::<Vec<_>>()
        .join(" || ");
    let prefix = BOOK.split("on in match {").next().expect("match");
    let suffix = BOOK
        .split("on in match {")
        .nth(1)
        .expect("match")
        .split_once("\n    }")
        .expect("end")
        .1;
    let failed = r#"out = Failed { ref = meta.app.ref as string }"#;
    for (body, count) in [
        (
            format!(
                r#"meta.app.ref == "x" => match {{ {all} => {failed}; _ => {failed} }}; _ => nothing"#
            ),
            0,
        ),
        (
            format!(
                r#"meta.app.ref == "x" => match {{ data is Completed => nothing; _ => {failed} }}; {all} => nothing; _ => nothing"#
            ),
            1,
        ),
        (
            format!(r#"({all}) && meta.app.ref == "x" => nothing; _ => {failed}"#),
            1,
        ),
        (format!("{all} => {failed}; _ => nothing"), 0),
    ] {
        let source = format!("{prefix}on in match {{ {body} }}{suffix}");
        let compiled = checked(&source);
        let warnings = catchalls(&compiled);
        assert_eq!(warnings.len(), count, "{body}: {warnings:?}");
        for warning in warnings {
            assert_eq!(field(warning, "case"), LOST);
            assert!(source[warning.spans()[0].range().start..].starts_with("_ => out = Failed"));
        }
    }
}

#[test]
fn public_examples_name_the_lost_answers_they_forward() {
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let catalog = ContractCatalog::try_m0().expect("standard contracts");
    for (name, source) in [
        (
            "agent-http",
            include_str!("../../../examples/agent-http.rkg"),
        ),
        (
            "file-pipeline",
            include_str!("../../../examples/file-pipeline.rkg"),
        ),
        (
            "keyed-retry",
            include_str!("../../../examples/keyed-retry.rkg"),
        ),
        (
            "webhook-to-partner",
            include_str!("../../../examples/webhook-to-partner.rkg"),
        ),
    ] {
        let compiled = rastok::compiler::compile_with_assets(&[source], &catalog, Some(&assets))
            .expect("published example compiles");
        assert!(
            catchalls(&compiled).is_empty(),
            "{name}: {:?}",
            compiled.warnings
        );
    }
}

#[test]
fn the_contract_mode_decides_which_exit_cases_can_hide_a_lost_answer() {
    for mode in ["read", "replace"] {
        let source = format!(
            r#"graph app : App {{
          input in: array<byte>
          connector f : File {{ mode = {mode}; path = "a.txt"; timeout = duration("1s") }}
          in -> f
          f.out -> nothing
          f.exit -> match {{ Completed -> nothing; _ -> nothing }}
        }}"#
        );
        let compiled = checked(&source);
        let warnings = catchalls(&compiled);
        assert_eq!(warnings.len(), 1, "{mode}");
        assert_eq!(
            field(warnings[0], "case"),
            "IoFailed|OutcomeUnknown|TimeoutExpired"
        );
    }
    let job = include_str!("../../../examples/echo.rkg").replace(
        "shell.exit -> nothing",
        "shell.exit -> match { Exited -> nothing; _ -> nothing }",
    );
    assert_eq!(
        field(catchalls(&checked(&job))[0], "case"),
        "CaptureFailed|DecodeFailed|OutcomeUnknown|OutputOverflow|TimeoutExpired"
    );
    let service = include_str!("fixtures/alpha_0_1_1/R-164-session-mock-in-one-advance.rkg")
        .replace(
            "agent.exit -> nothing",
            "agent.exit -> match { Exited -> nothing; _ -> nothing }",
        );
    assert!(catchalls(&checked(&service)).is_empty());
    let inbound = include_str!("../../../examples/agent-chat.rkg")
        .replace(
            "page.exit -> nothing",
            "page.exit -> match { Completed -> nothing; _ -> nothing }",
        )
        .replace(
            "clients.exit -> session_exit",
            "clients.exit -> match { Closed -> session_exit; _ -> session_exit }",
        );
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let compiled = rastok::compiler::compile_with_assets(
        &[&inbound],
        &ContractCatalog::try_m0().expect("standard contracts"),
        Some(&assets),
    )
    .expect("the inbound and Session routes compile");
    assert!(catchalls(&compiled).is_empty());
}

#[test]
fn explicitly_named_lost_answers_are_distinct_from_a_retry_with_a_key() {
    let named = include_str!("fixtures/language_0_2/lost-answer-named.rkg");
    let retry = include_str!("fixtures/language_0_2/lost-answer-retry.rkg");
    let a = checked(named);
    let b = checked(retry);
    assert_eq!(
        a.hash.to_string(),
        "bae85c85b5a1462b03aa6b6c4bc4bfe5ac57356aa151865a503d3061980e52ee"
    );
    assert!(catchalls(&a).is_empty());
    assert_eq!(
        b.hash.to_string(),
        "e14154fe487049dbdcf893c82b5976017b968919fbfdaf72b01caba9429b06fe"
    );
    assert_eq!(catchalls(&b).len(), 1);
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "CLI exit status and streams are the interface under test"
)]
fn the_four_call_programs_stay_executable_with_or_without_the_advisory() {
    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/language_0_2");
    for (name, warnings, scenarios) in [
        ("lost-answer-catchall", 1, 4),
        ("lost-answer-named", 0, 4),
        ("lost-answer-readback", 2, 4),
        ("lost-answer-retry", 1, 2),
    ] {
        let file = directory.join(format!("{name}.rkg"));
        for command in ["check", "simulate"] {
            let result = std::process::Command::new(env!("CARGO_BIN_EXE_rastok"))
                .arg(command)
                .arg(&file)
                .output()
                .expect("the CLI runs");
            let stderr = String::from_utf8(result.stderr).expect("diagnostics are UTF-8");
            assert_eq!(result.status.code(), Some(0), "{command} {name}: {stderr}");
            assert_eq!(
                stderr.matches("warning[W-MATCH-CATCHALL]").count(),
                warnings
            );
            if command == "simulate" {
                let stdout = String::from_utf8(result.stdout).expect("verdicts are UTF-8");
                assert_eq!(
                    stdout
                        .lines()
                        .filter(|line| line.starts_with("PASS "))
                        .count(),
                    scenarios
                );
                assert!(stdout.ends_with(&format!("{scenarios} scenario(s), 0 failed\n")));
            }
        }
    }
}
