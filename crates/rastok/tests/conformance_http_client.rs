//! `HttpClient` through the connector-neutral Call battery.
//!
//! A deterministic loopback HTTP/1.1 peer supplies portable world facts.
//! Protocol-specific H2/H3 tests live beside the private network engine; this
//! file proves that the hosted Driver obeys the generic journal and terminal
//! contract seen by every Call Connector.

#![cfg(feature = "hosted-http12")]
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::expect_used
)]

use rastok::connector::contract::ContractCatalog;
use rastok::connector::drivers::conformance::{
    DriverTestFixture, ExitCaseTest, InterleaveExpectation, InterleaveProbe, assert_conformant,
    verify,
};
use rastok::connector::drivers::{
    DriverRegistry, HttpClientConfig, HttpClientFactory, RuntimeDrivers,
};
use rastok::connector::stdlib::HTTP_CLIENT;
use rastok::deployment::{
    BootBindings, DeploymentProfile, EnvironmentName, SecretBinding, SecretMaterial, SecretName,
    SecretProvider, SecretProviderError, SecretProviderId, SecretVersion,
};
use rastok::envelope::{Data, Namespace, Value};
use rastok::journal::MemJournal;
use rastok::node;
use rastok::plan::GraphVersion;
use rastok::runtime::execution::Execution;
use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

struct LoopbackServer {
    address: SocketAddr,
    stopping: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl LoopbackServer {
    fn start() -> Self {
        let listener =
            TcpListener::bind("127.0.0.1:0").expect("the HTTP conformance listener binds");
        let address = listener
            .local_addr()
            .expect("the HTTP conformance listener has an address");
        let stopping = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&stopping);
        let thread = std::thread::spawn(move || {
            while let Ok((stream, _)) = listener.accept() {
                if observed.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::spawn(move || serve(stream));
            }
        });
        Self {
            address,
            stopping,
            thread: Some(thread),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    fn tls_url(&self, path: &str) -> String {
        format!("https://localhost:{}{path}", self.address.port())
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.address);
        if let Some(thread) = self.thread.take() {
            thread.join().expect("the HTTP conformance server joins");
        }
    }
}

fn serve(mut stream: TcpStream) {
    stream
        .set_read_timeout(Some(std::time::Duration::from_millis(250)))
        .expect("the conformance stream accepts a finite read timeout");
    let mut request = Vec::new();
    let mut chunk = [0u8; 4 * 1024];
    loop {
        let Ok(read) = stream.read(&mut chunk) else {
            return;
        };
        if read == 0 {
            return;
        }
        request.extend_from_slice(&chunk[..read]);
        if request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            break;
        }
        if request.len() > 64 * 1024 {
            return;
        }
    }
    let Ok(request) = std::str::from_utf8(&request) else {
        // A TLS ClientHello sent to the plain loopback peer is the stable
        // TlsFailed provocation. Closing here supplies no HTTP ambiguity.
        return;
    };
    let Some(path) = request
        .lines()
        .next()
        .and_then(|line| line.split_ascii_whitespace().nth(1))
    else {
        return;
    };
    let authorized = request.lines().any(|line| {
        line.split_once(':').is_some_and(|(name, value)| {
            name.eq_ignore_ascii_case("authorization") && value.trim() == "Bearer deployment-token"
        })
    });
    let (status, delay, content_type, body): (_, _, _, &[u8]) = match path {
        "/happy" => (200, 0, "text/plain", b"happy-response"),
        "/authenticated" if authorized => (200, 0, "text/plain", b"authenticated"),
        "/authenticated" => (401, 0, "text/plain", b"unauthorized"),
        "/large" => (200, 0, "text/plain", b"too-large"),
        "/bad-json" => (200, 0, "application/json", b"not-json"),
        "/server-error" => (503, 0, "text/plain", b"temporarily-unavailable"),
        "/projected-json" => (
            503,
            0,
            "application/json",
            br#"{"usage":{"tokens":12,"extra":true},"extra":"OMITTED-WIRE-DATA"}"#,
        ),
        "/first" => (200, 40, "text/plain", b"first-result"),
        "/second" => (200, 1, "text/plain", b"second-result"),
        "/mute" => {
            std::thread::sleep(std::time::Duration::from_millis(500));
            return;
        }
        _ => (200, 0, "text/plain", b"unknown"),
    };
    if delay != 0 {
        std::thread::sleep(std::time::Duration::from_millis(delay));
    }
    let response = format!(
        "HTTP/1.1 {status} OK\r\ncontent-type: {content_type}\r\nx-repeat: a\r\nx-repeat: b\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len(),
    );
    stream
        .write_all(response.as_bytes())
        .expect("the conformance peer writes response headers");
    stream
        .write_all(body)
        .expect("the conformance peer writes the response body");
}

fn probe(name: &str, url: &str, codec: &str, timeout: &str, max_body: &str) -> String {
    let route = if codec == "string" {
        r#"
  operator body {
    input in: struct { text: string }
    on in { out = data.text }
  }
  in -> body -> client -> out
  client.exit -> nothing
"#
    } else {
        "\n  in -> client -> out\n  client.exit -> nothing\n"
    };
    format!(
        r#"
graph {name} : App {{
  connector client : HttpClient {{
    url = "{url}"
    method = "POST"
    timeout = duration("{timeout}")
    codec = {codec}
    versions = ["http/1.1"]
    max_body = "{max_body}"
    idempotent = true; behavior = deterministic
  }}
{route}}}
"#,
    )
}

fn pair_probe(server: &LoopbackServer) -> String {
    format!(
        r#"
graph pair : App {{
  connector left : HttpClient {{
    url = "{}" ; timeout = duration("1s")
    codec = string ; versions = ["http/1.1"]
    idempotent = true; behavior = deterministic
  }}
  connector right : HttpClient {{
    url = "{}" ; timeout = duration("1s")
    codec = string ; versions = ["http/1.1"]
    idempotent = true; behavior = deterministic
  }}
  operator a {{
    input in: struct {{ a: string, b: string }}
    on in {{ out = data.a }}
  }}
  operator b {{
    input in: struct {{ a: string, b: string }}
    on in {{ out = data.b }}
  }}
  in -> a -> left -> out
  in -> b -> right -> out
  left.exit -> nothing
  right.exit -> nothing
}}
"#,
        server.url("/first"),
        server.url("/second"),
    )
}

fn unused_address() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("the refusal address can be reserved");
    listener.local_addr().expect("the refusal address is known")
}

fn registry() -> DriverRegistry {
    DriverRegistry::default()
        .try_with(Box::new(
            HttpClientFactory::try_new(HttpClientConfig::default())
                .expect("the HttpClient id is canonical"),
        ))
        .expect("HttpClient is registered once")
}

struct FixedSecretProvider;

impl SecretProvider for FixedSecretProvider {
    fn resolve(&self, binding: &SecretBinding) -> Result<SecretMaterial, SecretProviderError> {
        assert_eq!(binding.reference().as_str(), "providers/http/token");
        assert_eq!(binding.version().as_str(), "v3");
        SecretMaterial::new(b"deployment-token".to_vec())
    }
}

fn authenticated_boot(url: String) -> BootBindings {
    let reference = SecretName::new("providers/http/token").expect("logical secret reference");
    let binding = SecretBinding::new(
        reference.clone(),
        SecretProviderId::new("test.local/test@1").expect("stable provider id"),
        "HTTP_TEST_TOKEN",
        SecretVersion::new("v3").expect("stable secret version"),
    )
    .expect("versioned secret binding");
    let profile = DeploymentProfile::new(
        BTreeMap::from([(
            EnvironmentName::new("SERVICE_URL").expect("portable environment name"),
            Value::String(url),
        )]),
        BTreeMap::from([(reference, binding)]),
        None,
    )
    .expect("typed deployment profile");
    BootBindings::resolve(profile, &FixedSecretProvider).expect("all boot bindings resolve")
}

fn drive(execution: &mut Execution<'_>, journal: &mut MemJournal, world: &mut RuntimeDrivers<'_>) {
    let mut settled = false;
    for _ in 0..250 {
        execution
            .run_ready_with_drivers(journal, world)
            .expect("the authenticated graph drains");
        execution
            .poll_drivers(journal, world)
            .expect("the authenticated Driver pumps");
        execution
            .run_ready_with_drivers(journal, world)
            .expect("the authenticated completion drains");
        if !execution.has_open_obligations() {
            settled = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(settled, "the authenticated loopback call did not settle");
}

#[test]
fn deployment_secret_reaches_real_and_scripted_http_without_entering_artifacts() {
    let server = LoopbackServer::start();
    let source = r#"
graph authenticated : App {
  connector client : HttpClient {
    url = env("SERVICE_URL")
    auth_bearer = secret("providers/http/token")
    method = "POST"
    timeout = duration("1s")
    codec = string
    versions = ["http/1.1"]
    idempotent = true; behavior = deterministic
  }
  in -> client -> out
  client.exit -> nothing
}

lab authenticated {
  simulation scripted {
    mock client {
      on in {
        out = "scripted"
        exit = Completed { status = 200 }
      }
    }
    scenario same_plan {
      app.in = "request"
      expect app.out where data == "scripted"
    }
  }
}
"#;
    let compilation = rastok::compiler::compile(
        &[source],
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
    )
    .expect("the boot-bound client compiles");
    let boot = authenticated_boot(server.url("/authenticated"));
    let mut world = RuntimeDrivers::prepare_with_boot(&compilation.plan, &registry(), &boot)
        .expect("the real Driver resolves its exact boot inputs");
    let version = GraphVersion(1);
    let mut journal = MemJournal::new_with_deployment(
        version,
        rastok::time::Timestamp::UNIX_EPOCH,
        boot.attestation().clone(),
    );
    let mut execution = Execution::new_with_deployment(&compilation.plan, version, &boot);
    execution
        .accept_input(
            &mut journal,
            rastok::connector::exchange::IngressProposal {
                provenance: rastok::connector::exchange::IngressProvenance::single(
                    node::Path::new(["test"]).expect("valid provenance"),
                ),
                draft: rastok::connector::exchange::EnvelopeDraft {
                    port: node::Port::new("in").expect("valid input port"),
                    data: Data::materialized(Value::String(String::from("request"))),
                    ext: Namespace::new(),
                },
                sequence: rastok::connector::exchange::IngressSequence::Next,
                session: None,
            },
        )
        .expect("the request is admitted");
    drive(&mut execution, &mut journal, &mut world);
    assert!(execution.outputs().iter().any(|output| {
        output.envelope.data().materialized_value()
            == Some(&Value::String(String::from("authenticated")))
    }));

    let lab_runs =
        rastok::lab::run_with_boot(&compilation.plan, version, &compilation.labs[0], &boot);
    assert!(
        lab_runs.iter().all(|run| run.report.passed()),
        "{lab_runs:#?}"
    );

    let package = rastok::plan::encode(&compilation.plan, &compilation.hash);
    let inspected = format!(
        "{:?}\n{:?}\n{:?}\n{:?}",
        compilation.plan,
        boot,
        journal.records(),
        package
    );
    assert!(!inspected.contains("deployment-token"));
    assert!(inspected.contains("providers/http/token"));
}

#[test]
fn http_client_passes_the_connector_neutral_call_battery() {
    let server = LoopbackServer::start();
    let unreachable = unused_address();
    let fixture = DriverTestFixture {
        contract: &HTTP_CLIENT,
        source: probe("happy", &server.url("/happy"), "string", "1s", "1KiB"),
        input: "request",
        happy_exit_case: "Completed",
        provocations: vec![
            ExitCaseTest {
                exit_case: "ServerError",
                source: probe(
                    "server_error",
                    &server.url("/server-error"),
                    "string",
                    "1s",
                    "1KiB",
                ),
                input: "request",
            },
            ExitCaseTest {
                exit_case: "ConnectFailed",
                source: probe(
                    "connect_failed",
                    &format!("http://{unreachable}/missing"),
                    "json",
                    "1s",
                    "1KiB",
                ),
                input: "request",
            },
            ExitCaseTest {
                exit_case: "TlsFailed",
                source: probe("tls_failed", &server.tls_url("/tls"), "json", "1s", "1KiB"),
                input: "request",
            },
            ExitCaseTest {
                exit_case: "ProtocolFailed",
                source: probe(
                    "protocol_failed",
                    "ftp://example.invalid/request",
                    "json",
                    "1s",
                    "1KiB",
                ),
                input: "request",
            },
            ExitCaseTest {
                exit_case: "BodyTooLarge",
                source: probe("large", &server.url("/large"), "string", "1s", "4B"),
                input: "x",
            },
            ExitCaseTest {
                exit_case: "DecodeFailed",
                source: probe("bad_json", &server.url("/bad-json"), "json", "1s", "1KiB"),
                input: "request",
            },
        ],
        untestable: rastok::connector::drivers::conformance::HTTP_CLIENT_UNTESTABLE.to_vec(),
        mute_source: Some(probe(
            "mute",
            &server.url("/mute"),
            "string",
            "50ms",
            "1KiB",
        )),
        interleave: Some(InterleaveProbe {
            source: pair_probe(&server),
            a: "first-request",
            b: "second-request",
            expected: vec![
                InterleaveExpectation {
                    connector: node::Path::new(["left"]).expect("the left path is valid"),
                    data: Data::materialized(Value::String(String::from("first-result"))),
                },
                InterleaveExpectation {
                    connector: node::Path::new(["right"]).expect("the right path is valid"),
                    data: Data::materialized(Value::String(String::from("second-result"))),
                },
            ],
        }),
    };
    let report = verify(
        &fixture,
        &ContractCatalog::try_m0().expect("the standard catalogue holds"),
        &registry(),
    );

    assert_conformant(&report, &["DnsFailed", "OutcomeUnknown"]);
    assert_eq!(
        report.proven_cases,
        [
            "Completed",
            "ServerError",
            "ConnectFailed",
            "TlsFailed",
            "ProtocolFailed",
            "BodyTooLarge",
            "DecodeFailed",
            "TimeoutExpired",
        ],
    );
}

#[test]
fn physical_projected_attempts_keep_samples_before_retry_holds_or_publishes() {
    use rastok::accounting::accounting_observations;
    use rastok::journal::Record;
    use rastok::journal::retry_protocol::Fact;
    use rastok::recording::Recording;
    let server = LoopbackServer::start();
    // Only this inert local GET is declared idempotent, not model inference.
    let source = format!(
        r#"
graph app : App {{
  connector client : HttpClient + Retry {{
    url = "{}"; method = "GET"; codec = json; json_profile = projected
    output out: struct {{ usage: struct {{ tokens: ulong @measure(id = tokens, unit = "token") }}? }}
    timeout = duration("1s"); versions = ["http/1.1"]
    idempotent = true; behavior = deterministic
    Retry.attempts = 2; Retry.on = [ServerError]
  }}
  in -> client -> out
  client.exit -> nothing
}}
"#,
        server.url("/projected-json")
    );
    let compilation =
        rastok::compiler::compile(&[&source], &ContractCatalog::try_m0().expect("catalogue"))
            .expect("projected Retry");
    let mut world = RuntimeDrivers::prepare(&compilation.plan, &registry()).expect("HTTP binder");
    let version = GraphVersion(1);
    let mut journal = MemJournal::new(version);
    let mut execution = Execution::new_program(
        &compilation.plan,
        compilation.hash,
        version,
        rastok::time::Timestamp::UNIX_EPOCH,
        rastok::time::LogicalTime::from_nanoseconds(0),
        None,
    );
    execution
        .accept_input(
            &mut journal,
            rastok::connector::exchange::IngressProposal {
                provenance: rastok::connector::exchange::IngressProvenance::single(
                    node::Path::new(["wire-test"]).expect("provenance"),
                ),
                draft: rastok::connector::exchange::EnvelopeDraft {
                    port: node::Port::new("in").expect("port"),
                    data: Data::materialized(Value::Map(BTreeMap::new())),
                    ext: Namespace::new(),
                },
                sequence: rastok::connector::exchange::IngressSequence::Next,
                session: None,
            },
        )
        .expect("admission");
    drive(&mut execution, &mut journal, &mut world);
    let samples = accounting_observations(&compilation.plan, journal.records(), None)
        .expect("original samples");
    assert_eq!(
        samples.len(),
        2,
        "Held and Published each have one original sample"
    );
    assert_ne!(samples[0].envelope_id(), samples[1].envelope_id());
    assert!(samples.iter().all(|sample| sample.measures().len() == 1
        && sample.measures()[0].quantity().to_string() == "12"
        && sample.measures()[0].unit() == "token"));
    assert_eq!(
        execution.outputs().len(),
        1,
        "only the final response reaches the graph"
    );
    let dispositions: Vec<_> = journal
        .records()
        .iter()
        .filter_map(|record| match record {
            Record::Transaction(tx) => tx.retry_record.as_deref(),
            _ => None,
        })
        .flat_map(|packet| &packet.facts)
        .filter_map(|fact| match fact {
            Fact::Held(_) => Some("held"),
            Fact::Published(_) => Some("published"),
            _ => None,
        })
        .collect();
    assert_eq!(dispositions, ["held", "published"]);
    assert!(!format!("{:?}", journal.records()).contains("OMITTED-WIRE-DATA"));
    let recording = Recording::capture(&compilation, &journal, execution.logical_time())
        .expect("diagnostic recording");
    let decoded =
        Recording::decode(&recording.encode().expect("encode")).expect("independent decode");
    assert_eq!(decoded.records(), journal.records());
    for through in 0..=journal.records().len() {
        let (prefix, _) = decoded
            .inspect(through)
            .expect("every prefix recovers without Driver calls");
        assert_eq!(
            accounting_observations(decoded.plan(), prefix.records(), None)
                .expect("recovered samples"),
            accounting_observations(&compilation.plan, &journal.records()[..through], None)
                .expect("original samples")
        );
    }
}
