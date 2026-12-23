// The Driver layer IS the OS boundary: spawning, threads, and the
// clock are its business — the frontier lints stop at this file.
#![allow(clippy::disallowed_types, clippy::disallowed_methods)]
//! The real Process Driver behind its Connector contract: where the graph's
//! intent becomes an actual effect on the host.
//!
//! This Driver exposes an [`OutboundRole`] through its [`OutboundCall`] interface:
//! the Driver poller hands it journaled intents and collects its answers.
//! Nothing else changes shape —
//! the Lab's scripted worlds and real Drivers are interchangeable
//! behind the same trait, which is the point: a simulation exercises
//! exactly the machinery a run does, minus this file.

use crate::connector::driver::OutboundCall;
use crate::connector::driver::OutboundRole;
use crate::connector::exchange::CallOpen;
use crate::connector::exchange::CallResponse;
use crate::connector::exchange::CallStart;
use crate::connector::exchange::Completion;
use crate::connector::exchange::RequestPreparation;
use crate::connector::exchange::SchedulerCompletion;
use crate::connector::stdlib::OutputOverflowReason;
use crate::connector::stdlib::ProcessExit;
use crate::envelope::{Data, Envelope, Value};
use crate::plan::{AttrSetting, NodeKind};
use std::io::Read;
use std::io::Write;
use std::process::{Command, Stdio};

mod service;
pub use service::ProcessServiceFactory;

/// The selected mode's resolved settings — one pure conversion from
/// the travelling spec, judged in full BEFORE any effect
/// (D-2026-08-12-1, review rounds): the contract must be `Process`,
/// every Defaulted attribute must be present (the checker injected
/// it; absence is a violated invariant), every value must inhabit
/// its domain — the codec exhaustively, with NO fallback — and
/// nothing is silently dropped or re-defaulted. The Driver
/// consumes THIS, never the raw attribute table.
#[derive(Debug, Clone)]
struct ProcessSettings {
    command: String,
    args: Vec<String>,
    cwd: Option<String>,
    env: std::collections::BTreeMap<String, String>,
    codec: crate::connector::stdlib::RequestCodec,
    err_codec: crate::connector::stdlib::RequestCodec,
    max_output: u64,
}

/// The plan-side half of one Process binding. A fully static connector keeps
/// its resolved settings directly. An instance-bound connector keeps the
/// validated travelling sheet and resolves only the rows whose expressions
/// the Execution has already evaluated into the intent.
#[derive(Debug)]
struct ProcessBinding {
    spec: rastok_core::plan::ConnectorSpec,
    static_settings: Option<ProcessSettings>,
    request_codec: crate::connector::stdlib::RequestCodec,
}

impl ProcessBinding {
    fn try_from(spec: &rastok_core::plan::ConnectorSpec) -> Result<Self, ProcessSettingsError> {
        let dynamic = spec
            .attributes
            .iter()
            .any(|(_, setting)| matches!(setting, AttrSetting::Expr { .. }));
        if !dynamic {
            let settings = ProcessSettings::try_from(spec)?;
            return Ok(Self {
                spec: spec.clone(),
                request_codec: settings.codec,
                static_settings: Some(settings),
            });
        }

        // Binding still proves every plan-bound row before effects exist. The
        // placeholders carry no runtime meaning: they only let the same
        // exhaustive Process conversion judge the surrounding static sheet.
        // Core validation has already proved each Expr's declared domain and
        // phase; the actual value is judged again below when the intent binds.
        let mut shape = spec.clone();
        for (name, setting) in &mut shape.attributes {
            if !matches!(setting, AttrSetting::Expr { .. }) {
                continue;
            }
            let value = match name.as_str() {
                "command" | "cwd" => Value::String(String::new()),
                "args" => Value::Array(Vec::new()),
                "env" => Value::Map(std::collections::BTreeMap::new()),
                "timeout" => Value::Duration(1),
                _ => return Err(ProcessSettingsError::Unresolved("dynamic attribute")),
            };
            *setting = AttrSetting::Value(value);
        }
        let shape_settings = ProcessSettings::try_from(&shape)?;
        Ok(Self {
            spec: spec.clone(),
            static_settings: None,
            request_codec: shape_settings.codec,
        })
    }

    fn resolve(
        &self,
        values: &std::collections::BTreeMap<String, Value>,
    ) -> Result<ProcessSettings, ProcessSettingsError> {
        if let Some(settings) = &self.static_settings {
            return Ok(settings.clone());
        }
        let mut effective = self.spec.clone();
        for (name, setting) in &mut effective.attributes {
            if matches!(setting, AttrSetting::Expr { .. }) {
                let Some(value) = values.get(name) else {
                    return Err(ProcessSettingsError::Unresolved("instance attribute"));
                };
                *setting = AttrSetting::Value(value.clone());
            }
        }
        ProcessSettings::try_from(&effective)
    }
}

/// Pure, plan-bound half of the Process protocol, shared by the real Driver
/// and the Lab's scripted Driver. It owns framing and setting validation, but
/// can neither spawn nor observe a child process.
#[derive(Debug)]
pub(crate) struct ProcessRequestSettings {
    bindings: std::collections::BTreeMap<crate::node::Path, ProcessBinding>,
}

impl ProcessRequestSettings {
    pub(crate) fn prepare_service(
        &self,
        connector: &crate::node::Path,
        data: &Data,
        settings: &std::collections::BTreeMap<String, Value>,
        opening: bool,
    ) -> RequestPreparation {
        service::prepare(self, connector, data, settings, opening)
    }
    pub(crate) fn try_bind(
        plan: &crate::plan::ValidatedExecutionPlan,
        nodes: &[crate::node::Path],
    ) -> Result<Self, ProcessBindError> {
        let mut bindings = std::collections::BTreeMap::new();
        for path in nodes {
            let Some(node) = plan.plan().nodes.iter().find(|node| &node.path == path) else {
                return Err(ProcessBindError {
                    node: path.clone(),
                    reason: ProcessSettingsError::Unresolved("connector binding path"),
                });
            };
            let NodeKind::Connector(spec) = &node.body else {
                return Err(ProcessBindError {
                    node: path.clone(),
                    reason: ProcessSettingsError::Unresolved("connector binding kind"),
                });
            };
            match ProcessBinding::try_from(spec) {
                Ok(resolved) => {
                    bindings.insert(path.clone(), resolved);
                }
                Err(reason) => {
                    return Err(ProcessBindError {
                        node: path.clone(),
                        reason,
                    });
                }
            }
        }
        Ok(Self { bindings })
    }

    fn get(&self, connector: &crate::node::Path) -> Option<&ProcessBinding> {
        self.bindings.get(connector)
    }

    pub(crate) fn prepare_request(
        &self,
        connector: &crate::node::Path,
        data: &Data,
    ) -> RequestPreparation {
        let Some(binding) = self.get(connector) else {
            return RequestPreparation::Rejected(
                ProcessFailure::SpawnFailed {
                    message: format!("no Process binding owns `{connector}`"),
                }
                .into_completion(),
            );
        };
        crate::connector::stdlib::prepare_process_request(binding.request_codec, data)
    }
}

impl super::CallProtocol for ProcessRequestSettings {
    fn prepare_request(
        &self,
        connector: &crate::node::Path,
        data: &Data,
        _: &std::collections::BTreeMap<String, Value>,
    ) -> RequestPreparation {
        self.prepare_request(connector, data)
    }

    fn scheduler_completion(&self, completion: SchedulerCompletion) -> Completion {
        crate::connector::stdlib::process_scheduler_completion(completion)
    }
}

pub(super) fn bind_scripted_protocol(
    plan: &crate::plan::ValidatedExecutionPlan,
    nodes: &[crate::node::Path],
    _boot: &crate::deployment::BootBindings,
) -> Result<Box<dyn super::CallProtocol>, super::DriverFactoryError> {
    ProcessRequestSettings::try_bind(plan, nodes)
        .map(|request_settings| Box::new(request_settings) as Box<dyn super::CallProtocol>)
        .map_err(|error| super::DriverFactoryError::new(error.to_string()))
}

/// A violated `Process` invariant, typed so the refusal names the
/// exact invariant instead of concatenating prose at the fault site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessSettingsError {
    /// The spec belongs to another contract entirely.
    NotProcess(crate::connector::ContractId),
    /// A Defaulted attribute did not travel in the plan.
    Unresolved(&'static str),
    /// A mode this build has no Driver for.
    UnknownMode(String),
    /// `on_timeout` is fixed to `kill` on a job.
    OnTimeoutNotKill,
    /// The command is not a string.
    CommandNotString,
    /// An argument is not a string — nothing is dropped silently.
    ArgNotString(String),
    /// `cwd` is present but is not a string.
    CwdNotString,
    /// `env` is present but is not a string-keyed map.
    EnvNotMap,
    /// One environment entry is not a string.
    EnvValueNotString(String),
    /// A codec word outside the dispatch domain.
    UnknownCodec(String),
    /// `max_output` is not a declared byte size.
    NotASize(String),
    /// A budget this host's `Vec` cannot even EXPRESS
    /// (`> isize::MAX` on this target) — representability, not a
    /// memory promise.
    HostCapacity(u64),
    /// `timeout` is not a duration.
    TimeoutNotDuration,
}

impl core::fmt::Display for ProcessSettingsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NotProcess(contract) => write!(
                f,
                "the plan hands a `{contract}` connector to the Process Driver"
            ),
            Self::Unresolved(name) => write!(
                f,
                "the plan violates the Process contract: `{name}` is missing from the \
                 travelling sheet (the compiler resolves every attribute before a plan leaves)"
            ),
            Self::UnknownMode(word) => {
                write!(f, "the `{word}` mode has no Driver in this build")
            }
            Self::OnTimeoutNotKill => {
                write!(
                    f,
                    "`on_timeout` is fixed to `kill` for `Process(mode = job)`"
                )
            }
            Self::CommandNotString => write!(f, "the command attribute is not a string"),
            Self::ArgNotString(value) => write!(f, "an argument is not a string: found {value}"),
            Self::CwdNotString => write!(f, "the cwd attribute is not a string"),
            Self::EnvNotMap => write!(f, "the env attribute is not a string-keyed map"),
            Self::EnvValueNotString(_) => {
                write!(f, "one env entry is not a string")
            }
            Self::UnknownCodec(word) => {
                write!(f, "`{word}` is outside the Process framing domains")
            }
            Self::NotASize(text) => write!(f, "max_output `{text}` is not a size"),
            Self::HostCapacity(size) => write!(
                f,
                "this host cannot express a {size}-byte buffer (beyond its Vec limit)"
            ),
            Self::TimeoutNotDuration => write!(f, "the timeout attribute is not a duration"),
        }
    }
}

/// Every terminal Process fact that is not an observed child status.
///
/// The projection is the ordinary `ProcessExit` union. stderr is deliberately
/// absent: it is framed independently and emitted only on `err`.
#[derive(Debug, Clone, PartialEq)]
enum ProcessFailure {
    /// The OS refused a launch — or an intent reached an unbound
    /// path (the edge defense).
    SpawnFailed { message: String },
    /// The reply's CONTENT is invalid: JSON, UTF-8, framing; the
    /// offending detail is carried in the payload.
    DecodeFailed {
        message: String,
        line: Option<String>,
    },
    /// A pipe READ failed mid-run: the capture is incomplete for an
    /// I/O reason, not a content one. The payload is CLOSED and
    /// empty — the OS detail is scheduling-adjacent telemetry, and
    /// two racing pump failures must not journal their order
    /// (D-2026-08-12-1, review round).
    CaptureFailed,
    /// The AGGREGATE capture budget or the host's capture capacity
    /// was crossed. No `stream`, no exact `size`: the two pump
    /// threads have no total order, so naming the crossing stream
    /// or a drained byte-count would journal a thread race
    /// (D-2026-08-12-1, review round). `limit` is the declared
    /// budget.
    OutputOverflow {
        limit: u64,
        reason: OutputOverflowReason,
    },
}

/// One drain's bound AND the pump channel's capacity — shared, so a
/// drain can always empty what a full channel holds and hand back
/// control.
const CHANNEL_CAPACITY: usize = 64;

impl ProcessFailure {
    fn into_completion(self) -> Completion {
        let exit = match self {
            Self::SpawnFailed { message } => ProcessExit::SpawnFailed { message },
            Self::DecodeFailed { message, line } => ProcessExit::DecodeFailed { message, line },
            Self::CaptureFailed => ProcessExit::CaptureFailed,
            Self::OutputOverflow { limit, reason } => ProcessExit::OutputOverflow { limit, reason },
        };
        Completion::process_exit(exit)
    }
}

impl ProcessSettings {
    fn try_from(spec: &rastok_core::plan::ConnectorSpec) -> Result<Self, ProcessSettingsError> {
        use ProcessSettingsError as E;
        if spec.contract.as_str() != crate::connector::stdlib::PROCESS_CONNECTOR_ID {
            return Err(E::NotProcess(spec.contract.clone()));
        }
        let service = match spec.attribute("mode") {
            Some(AttrSetting::Word(word)) if word == "service" => true,
            Some(AttrSetting::Word(word)) if word == "job" => false,
            Some(AttrSetting::Word(word)) => return Err(E::UnknownMode(word.clone())),
            _ => return Err(E::Unresolved("mode")),
        };
        match spec.attribute("on_timeout") {
            None if service => {}
            Some(AttrSetting::Word(word)) if word == "kill" => {}
            Some(_) => return Err(E::OnTimeoutNotKill),
            None => return Err(E::Unresolved("on_timeout")),
        }
        let Some(AttrSetting::Value(crate::value::Value::String(command))) =
            spec.attribute("command")
        else {
            return Err(E::CommandNotString);
        };
        let args = match spec.attribute("args") {
            Some(AttrSetting::Value(crate::value::Value::Array(items))) => {
                let mut args = Vec::with_capacity(items.len());
                for item in items {
                    match item {
                        crate::value::Value::String(argument) => args.push(argument.clone()),
                        other => {
                            return Err(E::ArgNotString(
                                crate::value::ValueKind::of(other).to_string(),
                            ));
                        }
                    }
                }
                args
            }
            _ => return Err(E::Unresolved("args")),
        };
        let cwd = match spec.attribute("cwd") {
            Some(AttrSetting::Value(crate::value::Value::String(cwd))) => Some(cwd.clone()),
            Some(_) => return Err(E::CwdNotString),
            None => None,
        };
        let env = match spec.attribute("env") {
            Some(AttrSetting::Value(crate::value::Value::Map(entries))) => {
                let mut env = std::collections::BTreeMap::new();
                for (name, value) in entries {
                    let crate::value::Value::String(value) = value else {
                        return Err(E::EnvValueNotString(name.clone()));
                    };
                    env.insert(name.clone(), value.clone());
                }
                env
            }
            Some(_) => return Err(E::EnvNotMap),
            None => std::collections::BTreeMap::new(),
        };
        // EXHAUSTIVE: the Driver never re-interprets an unknown or
        // missing codec as `lines` — the fallback lives nowhere on
        // this path.
        let codec = match spec.attribute("codec") {
            Some(AttrSetting::Word(word)) if word == "lines" => {
                crate::connector::stdlib::RequestCodec::Lines
            }
            Some(AttrSetting::Word(word)) if word == "jsonl" => {
                crate::connector::stdlib::RequestCodec::Jsonl
            }
            Some(AttrSetting::Word(word)) if word == "bytes" => {
                crate::connector::stdlib::RequestCodec::Bytes
            }
            Some(AttrSetting::Word(word)) => return Err(E::UnknownCodec(word.clone())),
            _ => return Err(E::Unresolved("codec")),
        };
        let err_codec = match spec.attribute("err_codec") {
            Some(AttrSetting::Word(word)) if word == "lines" => {
                crate::connector::stdlib::RequestCodec::Lines
            }
            Some(AttrSetting::Word(word)) if word == "bytes" => {
                crate::connector::stdlib::RequestCodec::Bytes
            }
            Some(AttrSetting::Word(word)) => return Err(E::UnknownCodec(word.clone())),
            _ => return Err(E::Unresolved("err_codec")),
        };
        let budget_name = if service { "max_frame" } else { "max_output" };
        let max_output = match spec.attribute(budget_name) {
            Some(AttrSetting::Value(crate::value::Value::String(limit))) => {
                match crate::connector::byte_size(limit) {
                    Some(size) => {
                        // The SYNTAX bound is target-independent
                        // (contract::MAX_BYTE_SIZE). The binding
                        // proves REPRESENTABILITY on this host — a
                        // `Vec` holds at most `isize::MAX` bytes —
                        // never that the memory exists: allocation
                        // is judged at intake, chunk by chunk,
                        // through `try_reserve`.
                        let vec_limit = u64::try_from(isize::MAX).unwrap_or(u64::MAX);
                        if size > vec_limit {
                            return Err(E::HostCapacity(size));
                        }
                        size
                    }
                    None => return Err(E::NotASize(limit.clone())),
                }
            }
            _ => return Err(E::Unresolved(budget_name)),
        };
        if let Some(setting) = spec.attribute("timeout")
            && !matches!(
                setting,
                AttrSetting::Value(crate::value::Value::Duration(_))
            )
        {
            return Err(E::TimeoutNotDuration);
        }
        Ok(Self {
            command: command.clone(),
            args,
            cwd,
            env,
            codec,
            err_codec,
            max_output,
        })
    }
}

/// The `Process` Driver, job mode: one envelope, one spawn. stdin
/// carries the codec-framed request; the complete stdout at exit
/// becomes the one reply. The process boundary is the correlation.
///
/// The Driver is asynchronous, as the [`OutboundCall`] contract
/// demands: a Driver answers or stays silent — it never times itself out. Only
/// the scheduler constructs TimeoutExpired; when the Execution closes a
/// call, [`OutboundCall::cancel`] kills the child. Every pipe drains on
/// its own detached thread through a channel, so a descendant that
/// inherits the pipes can never hang this process: readers are never
/// joined, only drained.
///
/// Job-mode stdout and stderr are framed independently onto ordinary `out`
/// and `err` emissions; every completion ends with one typed `exit` fact.
#[derive(Debug)]
pub struct Process<'plan> {
    /// The borrow anchoring this world to its VALIDATED plan for
    /// the whole run — the settings below were resolved from it at
    /// binding, and the proof may not be dropped or replaced while
    /// children fly.
    _plan: &'plan crate::plan::ValidatedExecutionPlan,
    /// Every Process connector's binding. Plan rows resolve before the
    /// journal exists; instance rows arrive as already-evaluated values on the
    /// intent and are converted once per logical instance.
    request_settings: ProcessRequestSettings,
    runs: Vec<Run>,
    answers: Vec<CallResponse>,
}

/// Why a plan cannot BIND to the Process Driver, surfaced at
/// construction, before the Execution opens anything.
#[derive(Debug)]
pub struct ProcessBindError {
    /// The refusing connector.
    pub node: crate::node::Path,
    reason: ProcessSettingsError,
}

impl ProcessBindError {
    /// The typed reason — callers can dispatch on it instead of
    /// parsing prose.
    #[must_use]
    pub fn reason(&self) -> &ProcessSettingsError {
        &self.reason
    }
}

impl core::fmt::Display for ProcessBindError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "`{}` cannot bind: {}", self.node, self.reason)
    }
}

impl std::error::Error for ProcessBindError {}

/// One in-flight child.
#[derive(Debug)]
struct Run {
    call_id: crate::connector::exchange::CallId,
    codec: crate::connector::stdlib::RequestCodec,
    err_codec: crate::connector::stdlib::RequestCodec,
    child: std::process::Child,
    chunks: std::sync::mpsc::Receiver<Chunk>,
    capture: Capture,
    exit: Option<std::process::ExitStatus>,
    group_killed: bool,
}

/// The CHILD-FREE capture state (`try_reserve` consults the host,
/// so absorption is not pure — the terminal REDUCER is): chunks are
/// absorbed one by one, and the verdict reduces by full fixed
/// PRIORITY over everything observed up to the tripping drain —
/// `Budget` over `Capacity` over `CaptureFailed` — never by the
/// arrival order of two racing pumps (D-2026-08-12-1, review
/// round). `Budget` is a pure function of the observed totals, so
/// it must outrank the environmental facts in EVERY order.
#[derive(Debug)]
struct Capture {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    /// Bytes SEEN on each stream, in u64: the budget check, so the
    /// buffers never hold a byte past the cap and a 32-bit host
    /// never allocates toward a bound its `Vec` cannot express.
    observed_out: u64,
    observed_err: u64,
    max_output: u64,
    /// The capture verdict: whether the DECLARED budget or the
    /// host's capture capacity spoke. No stream, no byte-count —
    /// the two pumps have no total order, and the journal must not
    /// record a thread race (D-2026-08-12-1, review round).
    overflow: Option<OutputOverflowReason>,
    /// A pipe read failed: the capture is incomplete and the reply
    /// refuses as the typed CaptureFailed — truncated bytes are
    /// never presented as the whole.
    read_failure: bool,
    out_eof: bool,
    err_eof: bool,
    /// TEST SEAM: forces `try_reserve` refusal so the Capacity path
    /// is provable without a real memory shortage. Always false in
    /// production construction.
    capacity_refused: bool,
}

impl Capture {
    fn new(max_output: u64) -> Self {
        Self {
            stdout: Vec::new(),
            stderr: Vec::new(),
            observed_out: 0,
            observed_err: 0,
            max_output,
            overflow: None,
            read_failure: false,
            out_eof: false,
            err_eof: false,
            capacity_refused: false,
        }
    }

    /// Absorbs one chunk under the aggregate budget. `Budget` may
    /// UPGRADE an earlier `Capacity` verdict (it is deterministic in
    /// the observed totals); nothing downgrades.
    fn absorb(&mut self, chunk: Chunk) {
        let (bytes, is_out) = match chunk {
            Chunk::Out(bytes) => (bytes, true),
            Chunk::Err(bytes) => (bytes, false),
            Chunk::OutEof => {
                self.out_eof = true;
                return;
            }
            Chunk::ErrEof => {
                self.err_eof = true;
                return;
            }
            Chunk::ReadFailed => {
                self.read_failure = true;
                return;
            }
        };
        if is_out {
            self.observed_out = self.observed_out.saturating_add(bytes.len() as u64);
        } else {
            self.observed_err = self.observed_err.saturating_add(bytes.len() as u64);
        }
        if self.observed_out.saturating_add(self.observed_err) > self.max_output {
            // Deterministic in the totals — outranks Capacity in
            // every order.
            self.overflow = Some(OutputOverflowReason::Budget);
        }
        if self.overflow.is_some() {
            return;
        }
        let buffer = if is_out {
            &mut self.stdout
        } else {
            &mut self.stderr
        };
        if self.capacity_refused || buffer.try_reserve(bytes.len()).is_err() {
            self.overflow = Some(OutputOverflowReason::Capacity);
        } else {
            buffer.extend_from_slice(&bytes);
        }
    }

    /// The terminal verdict over everything observed so far — the
    /// fixed-priority reducer: a budget/capacity overflow outranks a
    /// read loss, whatever order the pumps delivered them in.
    fn verdict(&self) -> Option<ProcessFailure> {
        if let Some(reason) = self.overflow {
            return Some(ProcessFailure::OutputOverflow {
                limit: self.max_output,
                reason,
            });
        }
        if self.read_failure {
            return Some(ProcessFailure::CaptureFailed);
        }
        None
    }
}

/// One drained slice of a pipe, or its end-of-stream marker — the
/// deterministic completion protocol: a reply is final when both
/// streams have marked EOF, not after a scheduling-dependent grace.
#[derive(Debug)]
enum Chunk {
    Out(Vec<u8>),
    Err(Vec<u8>),
    OutEof,
    ErrEof,
    /// A pipe READ failed mid-run — not end-of-stream: the captured
    /// bytes are incomplete and must never be presented as the
    /// whole. Carries NOTHING: the OS detail would race between two
    /// failing pumps (D-2026-08-12-1, review round).
    ReadFailed,
}

/// Statically linked job factory for `std/process@1`.
#[derive(Debug)]
pub struct ProcessFactory {
    id: crate::connector::ContractId,
}

impl ProcessFactory {
    /// Constructs the factory after checking the built-in stable id through
    /// the same canonical parser used for package and plugin identities.
    ///
    /// # Errors
    ///
    /// The built-in constant ceased to be a canonical Connector id.
    pub fn try_new() -> Result<Self, crate::connector::ContractIdError> {
        Ok(Self {
            id: crate::connector::ContractId::parse(
                crate::connector::stdlib::PROCESS_CONNECTOR_ID,
            )?,
        })
    }
}

impl super::DriverFactory for ProcessFactory {
    fn name(&self) -> &str {
        "process-job"
    }
    fn exchange(&self) -> crate::connector::ExchangeKind {
        crate::connector::ExchangeKind::Call
    }
    fn modes(&self) -> &[&str] {
        &["job"]
    }

    fn contract_id(&self) -> &crate::connector::ContractId {
        &self.id
    }

    fn roles(&self) -> crate::connector::ConnectorDirection {
        crate::connector::ConnectorDirection::Outbound
    }

    fn create<'plan>(
        &self,
        plan: &'plan crate::plan::ValidatedExecutionPlan,
        nodes: &[crate::node::Path],
    ) -> Result<Box<dyn crate::connector::driver::Driver + 'plan>, super::DriverFactoryError> {
        Process::try_bind(plan, nodes)
            .map(|driver| Box::new(driver) as Box<dyn crate::connector::driver::Driver + 'plan>)
            .map_err(|error| super::DriverFactoryError::new(error.to_string()))
    }
}

impl crate::connector::driver::Driver for Process<'_> {
    fn inbound_role(&mut self) -> Option<&mut dyn crate::connector::driver::InboundRole> {
        None
    }

    fn outbound_role(&mut self) -> Option<&mut dyn OutboundRole> {
        Some(self)
    }
}

impl<'plan> Process<'plan> {
    /// Binds a specialized Driver to every Process job of one
    /// validated plan, resolving all settings up front: a
    /// configuration defect refuses HERE — before any journaled
    /// open — and `SpawnFailed` is reserved for the OS actually
    /// refusing a launch (D-2026-08-12-1, review rounds).
    ///
    /// # Errors
    ///
    /// The first Process connector whose resolved settings refuse. Other
    /// contract families are deliberately ignored: application-wide coverage
    /// belongs to [`super::RuntimeDrivers`], never to one specialized Driver.
    pub fn try_new(
        plan: &'plan crate::plan::ValidatedExecutionPlan,
    ) -> Result<Self, ProcessBindError> {
        let nodes: Vec<_> = plan
            .plan()
            .nodes
            .iter()
            .filter_map(|node| {
                node.connector()
                    .filter(|spec| {
                        spec.contract.as_str() == crate::connector::stdlib::PROCESS_CONNECTOR_ID
                            && spec.exchange == crate::connector::ExchangeKind::Call
                    })
                    .and_then(|_| node.executor_path().cloned())
            })
            .collect();
        Self::try_bind(plan, &nodes)
    }

    fn try_bind(
        plan: &'plan crate::plan::ValidatedExecutionPlan,
        nodes: &[crate::node::Path],
    ) -> Result<Self, ProcessBindError> {
        let request_settings = ProcessRequestSettings::try_bind(plan, nodes)?;
        Ok(Self {
            _plan: plan,
            request_settings,
            runs: Vec::new(),
            answers: Vec::new(),
        })
    }

    fn launch(&mut self, intent: &CallOpen, request: &Envelope) -> Result<Run, Completion> {
        let Some(binding) = self.request_settings.get(&intent.connector_path) else {
            return Err(ProcessFailure::SpawnFailed {
                message: "no Process binding serves this connector (unknown path, or another \
                          contract this specialized Driver does not carry)"
                    .to_string(),
            }
            .into_completion());
        };
        // The Execution evaluates and type-checks instance rows before `l:start`.
        // This conversion is the Driver's typed belt: it never evaluates an
        // expression or supplies a default.
        let settings = binding
            .resolve(&intent.resolved_settings)
            .map_err(|error| {
                ProcessFailure::SpawnFailed {
                    message: format!("a validated Process instance setting refused: {error}"),
                }
                .into_completion()
            })?;
        // The machine prepared and sealed the bytes; the Driver
        // TRANSPORTS them — recomputing would reopen the gap between
        // sealed and sent.
        let framed = intent.prepared.bytes().to_vec();
        let _ = request;
        let mut builder = Command::new(&settings.command);
        builder
            .args(&settings.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(cwd) = &settings.cwd {
            builder.current_dir(cwd);
        }
        // `env` is an explicit override map. The child keeps the host
        // environment when the attribute is absent, matching Command's
        // existing boundary behavior; written keys replace inherited ones.
        builder.envs(&settings.env);
        // Its own process group: a kill reaches every descendant, so
        // no orphan can keep the pipes — or a pump thread — alive.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut builder, 0);
        let mut child = match builder.spawn() {
            Ok(child) => child,
            Err(error) => {
                return Err(ProcessFailure::SpawnFailed {
                    message: error.to_string(),
                }
                .into_completion());
            }
        };
        // Detached pipe pumps: chunks flow through the channel; the
        // threads die with their pipes and are never waited on.
        let stdin = child.stdin.take();
        std::thread::spawn(move || {
            if let Some(mut stdin) = stdin {
                // A child that exits without draining stdin is a
                // broken pipe, not a fault.
                let _ = stdin.write_all(&framed);
            }
        });
        // Bounded channel: the pumps block when the collector lags,
        // so an unread flood costs at most the channel's window —
        // the cap is a memory bound, not just a reply bound.
        let (sender, chunks) = std::sync::mpsc::sync_channel(CHANNEL_CAPACITY);
        match child.stdout.take() {
            Some(pipe) => {
                let sender = sender.clone();
                std::thread::spawn(move || poll_pipe(pipe, &sender, Chunk::Out, Chunk::OutEof));
            }
            None => {
                let _ = sender.send(Chunk::OutEof);
            }
        }
        match child.stderr.take() {
            Some(pipe) => {
                std::thread::spawn(move || poll_pipe(pipe, &sender, Chunk::Err, Chunk::ErrEof));
            }
            None => {
                let _ = sender.send(Chunk::ErrEof);
            }
        }
        Ok(Run {
            call_id: intent.call_id,
            codec: settings.codec,
            err_codec: settings.err_codec,
            child,
            chunks,
            capture: Capture::new(settings.max_output),
            exit: None,
            group_killed: false,
        })
    }
}

/// Kills a child and, on Unix, its whole process group — the group
/// id is the child's pid, set at spawn.
fn kill_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        // `kill -- -PGID` without libc: forbid(unsafe_code) holds.
        // Stderr is discarded — signalling a group whose leader is
        // already a zombie is a normal race, noisy on macOS.
        let _ = Command::new("kill")
            .args(["-9", "--", &format!("-{}", child.id())])
            .stderr(Stdio::null())
            .stdout(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Reads one pipe to its end in bounded chunks, sending each through
/// the channel and closing with the EOF marker; a closed receiver
/// ends the pump.
fn poll_pipe<P: Read>(
    mut pipe: P,
    sender: &std::sync::mpsc::SyncSender<Chunk>,
    wrap: fn(Vec<u8>) -> Chunk,
    eof: Chunk,
) {
    let mut buffer = [0u8; 8192];
    loop {
        match pipe.read(&mut buffer) {
            Ok(0) => {
                let _ = sender.send(eof);
                return;
            }
            // A signal is not a verdict — read again.
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => {
                // A failed READ is not an EOF: the loss travels as
                // its own fact, then the stream closes.
                let _ = sender.send(Chunk::ReadFailed);
                let _ = sender.send(eof);
                return;
            }
            Ok(read) => {
                if sender.send(wrap(buffer[..read].to_vec())).is_err() {
                    return;
                }
            }
        }
    }
}

impl Run {
    /// Cancellation can race with EOF or a capture failure. Once reaped,
    /// the numeric process group id must not be signalled again.
    fn kill_group_once(&mut self) {
        if !self.group_killed {
            kill_group(&mut self.child);
            self.group_killed = true;
        }
    }

    /// Drains arrived chunks into the capture state. `max_output`
    /// is the AGGREGATE budget across stdout and stderr
    /// (D-2026-08-12-1, review round); the verdict reduces by fixed
    /// priority in [`Capture::verdict`].
    fn collect(&mut self) -> bool {
        // BOUNDED: `try_iter` walks a live channel that concurrent
        // pumps keep feeding — one drain takes at most a channel's
        // worth, so the return to the scheduler (and the kill on a
        // terminal fact) stays guaranteed under an infinite
        // producer.
        for chunk in self.chunks.try_iter().take(CHANNEL_CAPACITY) {
            self.capture.absorb(chunk);
        }
        self.capture.verdict().is_some()
    }

    /// Whether the reply is final: the child exited and both streams
    /// marked EOF — a protocol, not a grace delay. The markers are
    /// guaranteed: at the leader's exit [`Process::poll_responses`] kills the
    /// remaining group, so the pipes close and the EOFs follow.
    fn finished(&self) -> bool {
        self.exit.is_some() && self.capture.out_eof && self.capture.err_eof
    }

    /// The reply of a finished run.
    fn settle(mut self, status: std::process::ExitStatus) -> CallResponse {
        self.collect();
        let completion = if let Some(failure) = self.capture.verdict() {
            failure.into_completion()
        } else {
            let stdout = std::mem::take(&mut self.capture.stdout);
            let stderr = std::mem::take(&mut self.capture.stderr);
            match (
                frame_channel(stdout, self.codec, "stdout"),
                frame_channel(stderr, self.err_codec, "stderr"),
            ) {
                (Ok(out), Ok(err)) => {
                    let (exit_code, signal) = process_status(status);
                    Completion::process(out, err, ProcessExit::Exited { exit_code, signal })
                }
                (Err(failure), _) | (_, Err(failure)) => failure.into_completion(),
            }
        };
        CallResponse {
            call_id: self.call_id,
            completion,
        }
    }
}

/// Portable view of an observed child status. A signal-only Unix status uses
/// `exit_code = -1`; the signal remains independently available for policy.
fn process_status(status: std::process::ExitStatus) -> (i32, Option<i32>) {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        (status.code().unwrap_or(-1), status.signal())
    }
    #[cfg(not(unix))]
    {
        (status.code().unwrap_or(-1), None)
    }
}

/// Frames one fully captured physical channel into ordinary unit payloads.
/// No caller publishes until both channels and the terminal fact are ready.
fn frame_channel(
    bytes: Vec<u8>,
    codec: crate::connector::stdlib::RequestCodec,
    channel: &'static str,
) -> Result<Vec<Data>, ProcessFailure> {
    match codec {
        crate::connector::stdlib::RequestCodec::Bytes => Ok((!bytes.is_empty())
            .then(|| Data::materialized(Value::Bytes(bytes)))
            .into_iter()
            .collect()),
        crate::connector::stdlib::RequestCodec::Lines => {
            let text = String::from_utf8(bytes).map_err(|_| ProcessFailure::DecodeFailed {
                message: format!("{channel} is not valid UTF-8"),
                line: None,
            })?;
            Ok(decode_lines(&text)
                .into_iter()
                .map(|line| Data::materialized(Value::String(line)))
                .collect())
        }
        crate::connector::stdlib::RequestCodec::Jsonl => {
            let text = String::from_utf8(bytes).map_err(|_| ProcessFailure::DecodeFailed {
                message: format!("{channel} is not valid UTF-8"),
                line: None,
            })?;
            decode_jsonl(&text).map(|items| items.into_iter().map(Data::materialized).collect())
        }
    }
}

/// Exact line framing: newline terminators are removed, empty lines are
/// values, a final non-empty unterminated line is accepted, and an empty
/// channel emits nothing.
fn decode_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    text.strip_suffix('\n')
        .unwrap_or(text)
        .split('\n')
        .map(String::from)
        .collect()
}

/// Decodes one complete JSONL channel into its unit line values
/// (D-2026-08-11-1): each `\n`-framed line through the house
/// reader — exact numbers, duplicate keys refused; the trailing
/// newline's empty tail is framing; an interior empty or trailing
/// garbage line refuses with the offending line in the message.
fn decode_jsonl(stdout: &str) -> Result<Vec<Value>, ProcessFailure> {
    let mut items = Vec::new();
    // An empty channel emits no values; a lone `\n` is one empty
    // line and refuses below — the framing is judged before the
    // terminator is stripped, so no invalid line is silently lost.
    if stdout.is_empty() {
        return Ok(items);
    }
    let body = stdout.strip_suffix('\n').unwrap_or(stdout);
    for line in body.split('\n') {
        let (value, consumed) =
            rastok_core::json::parse_value(line).map_err(|error| ProcessFailure::DecodeFailed {
                message: format!("line does not parse: {}", error.message),
                line: Some(String::from(line)),
            })?;
        // JSON's own whitespace alphabet, exactly (space, tab, CR —
        // LF cannot appear inside a line): a non-breaking space is
        // trailing content, not padding.
        if line[consumed..]
            .bytes()
            .all(|byte| matches!(byte, b' ' | b'\t' | b'\r'))
        {
            items.push(value);
        } else {
            return Err(ProcessFailure::DecodeFailed {
                message: String::from("line carries trailing content after its JSON value"),
                line: Some(String::from(line)),
            });
        }
    }
    Ok(items)
}

impl OutboundCall for Process<'_> {
    fn prepare_request(
        &mut self,
        connector: &crate::node::Path,
        data: &Data,
        _resolved_settings: &std::collections::BTreeMap<String, Value>,
    ) -> RequestPreparation {
        self.request_settings.prepare_request(connector, data)
    }

    fn scheduler_completion(
        &mut self,
        _connector: &crate::node::Path,
        completion: SchedulerCompletion,
    ) -> Completion {
        crate::connector::stdlib::process_scheduler_completion(completion)
    }

    fn start(&mut self, intent: &CallOpen, request: &Envelope) -> CallStart {
        match self.launch(intent, request) {
            Ok(run) => self.runs.push(run),
            Err(completion) => self.answers.push(CallResponse {
                call_id: intent.call_id,
                completion,
            }),
        }
        CallStart::Started
    }

    fn poll_responses(&mut self) -> Vec<CallResponse> {
        let mut answers = std::mem::take(&mut self.answers);
        let mut still_running = Vec::new();
        for mut run in self.runs.drain(..) {
            if run.collect() {
                // A tripped cap or a failed read is a hard verdict:
                // the whole process group dies now, and the answer
                // is the matching typed refusal.
                run.kill_group_once();
                let completion = run
                    .capture
                    .verdict()
                    .unwrap_or(ProcessFailure::CaptureFailed)
                    .into_completion();
                answers.push(CallResponse {
                    call_id: run.call_id,
                    completion,
                });
                continue;
            }
            if run.exit.is_none() {
                match run.child.try_wait() {
                    Ok(Some(status)) => run.exit = Some(status),
                    Ok(None) => {}
                    Err(_error) => {
                        let call_id = run.call_id;
                        run.kill_group_once();
                        answers.push(CallResponse {
                            call_id,
                            // No child status was observed, and inventing one
                            // would make policy nondeterministic. The closed
                            // capture failure case terminates the invocation.
                            completion: ProcessFailure::CaptureFailed.into_completion(),
                        });
                        continue;
                    }
                }
            }
            match run.exit {
                // Complete by protocol: exit seen and both EOFs in.
                Some(status) if run.finished() => answers.push(run.settle(status)),
                Some(_) => {
                    // The leader exited: "stdout complete at exit"
                    // means the job is OVER — any descendant still
                    // holding the pipes dies with the group now, so
                    // the EOF markers are guaranteed to arrive on a
                    // later poll. Deterministic, no timeout needed.
                    run.kill_group_once();
                    still_running.push(run);
                }
                None => still_running.push(run),
            }
        }
        self.runs = still_running;
        answers
    }

    fn cancel(&mut self, call_id: &crate::connector::exchange::CallId) {
        if let Some(run) = self.runs.iter_mut().find(|run| &run.call_id == call_id) {
            // The whole process GROUP dies: descendants inherited the
            // pipes with the group, and the group takes them down. Keep the
            // run until wait+EOF produce the ordinary observed Exited fact;
            // bounded Closing, not cancellation itself, decides whether that
            // observation arrived in time.
            run.kill_group_once();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::compile;
    use crate::connector::contract::ContractCatalog;
    use crate::connector::exchange::EnvelopeDraft;
    use crate::connector::exchange::IngressProposal;
    use crate::connector::exchange::IngressProvenance;
    use crate::connector::exchange::IngressSequence;
    use crate::envelope::Namespace;
    use crate::journal::{CallStatus, MemJournal, Record};
    use crate::plan::GraphVersion;
    use crate::runtime::execution::Execution;
    use crate::runtime::execution::inspection::EnvelopeView;

    const CAT_PROBE: &str = r#"
graph real : App {
  connector echo : Process {
    mode = job ; command = "cat"
    codec = lines
    idempotent = true; behavior = deterministic
  }

  operator shout {
    input in: struct { text: string }
    on in where data.text != "" {
      out = data.text
    }
  }

  in -> shout -> echo -> out
  echo.err -> nothing
  echo.exit -> nothing
}
"#;

    fn submission_data(data: Data) -> IngressProposal {
        IngressProposal {
            provenance: IngressProvenance::single(crate::node::Path::new(["cli"]).unwrap()),
            draft: EnvelopeDraft {
                port: crate::node::Port::new("in").unwrap(),
                data,
                ext: Namespace::new(),
            },
            sequence: IngressSequence::Next,
            session: None,
        }
    }

    fn submission(message: &str) -> IngressProposal {
        submission_data(Data::materialized(Value::Struct(vec![(
            String::from("text"),
            Value::String(String::from(message)),
        )])))
    }

    /// Drives one submission to stability against real children: the
    /// wall clock maps onto the virtual clock in small steps, so
    /// declared budgets expire for real and the scheduler — never
    /// the Driver — constructs the timeouts.
    fn run_submission(
        source: &str,
        submission: IngressProposal,
    ) -> (MemJournal, Vec<Envelope>, Vec<Envelope>, Vec<EnvelopeView>) {
        let compilation = compile(
            &[source],
            &ContractCatalog::try_m0().expect("the standard catalogue holds"),
        )
        .expect("a valid plan");
        let mut journal = MemJournal::new(GraphVersion(1));
        let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
        execution.enable_envelope_views();
        let registry = crate::connector::drivers::DriverRegistry::default()
            .try_with(Box::new(ProcessFactory::try_new().unwrap()))
            .unwrap();
        let mut world =
            crate::connector::drivers::RuntimeDrivers::prepare(&compilation.plan, &registry)
                .expect("the plan binds");
        execution.accept_input(&mut journal, submission).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            execution
                .run_ready_with_drivers(&mut journal, &mut world)
                .unwrap();
            let report = execution.poll_drivers(&mut journal, &mut world).unwrap();
            execution
                .run_ready_with_drivers(&mut journal, &mut world)
                .unwrap();
            if execution.is_stable() {
                break;
            }
            if report.settled == 0 {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the run wedged: neither settled nor expired"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
                execution
                    .advance_to(
                        &mut journal,
                        &mut world,
                        execution.logical_time()
                            + crate::time::Duration::from_nanoseconds(10_000_000),
                    )
                    .unwrap();
            }
        }
        (
            journal,
            execution
                .outputs()
                .iter()
                .map(|output| output.envelope.clone())
                .collect(),
            execution
                .envelope_views()
                .iter()
                .filter(|item| item.node.is_some() && item.port.name() == "err")
                .map(|item| item.envelope.clone())
                .collect(),
            execution.envelope_views().to_vec(),
        )
    }

    fn run(
        source: &str,
        message: &str,
    ) -> (MemJournal, Vec<Envelope>, Vec<Envelope>, Vec<EnvelopeView>) {
        run_submission(source, submission(message))
    }

    fn source_values<'a>(observed: &'a [EnvelopeView], port: &str) -> Vec<&'a Value> {
        observed
            .iter()
            .filter(|item| item.node.is_some() && item.port.name() == port)
            .map(|item| match item.envelope.data() {
                Data::Materialized(value) => value,
                Data::Encoded { .. } => panic!("a Process test root value is materialized"),
            })
            .collect()
    }

    fn one_exit<'a>(observed: &'a [EnvelopeView], case: &str) -> &'a [(String, Value)] {
        let values = source_values(observed, "exit");
        assert_eq!(values.len(), 1, "one terminal fact per invocation");
        let Value::TaggedUnion(tagged) = values[0] else {
            panic!("Process.exit carries ProcessExit");
        };
        assert_eq!(tagged.case, case);
        &tagged.payload
    }

    #[test]
    fn the_world_actually_answers() {
        let (journal, outputs, errors, observed) = run(CAT_PROBE, "salut");
        assert!(errors.is_empty());
        assert_eq!(outputs.len(), 1);
        // `lines` publishes one envelope per line without its delimiter.
        assert_eq!(
            outputs[0].data(),
            &Data::materialized(Value::String(String::from("salut")))
        );
        let exit = one_exit(&observed, "Exited");
        assert_eq!(exit[0], (String::from("exit_code"), Value::Int(0)));
        // The same normative sequence as the scripted world — the
        // Driver changed, the machine did not.
        let closed = journal.records().iter().any(|record| {
            matches!(
                record,
                Record::Egress(crate::journal::EgressRecord::Call(o))
                    if matches!(o.status, CallStatus::Closed(_))
            )
        });
        assert!(closed, "the call closed against a real child process");
    }

    #[test]
    fn bytes_framing_preserves_non_text_stdin_and_stdout() {
        let source = r#"
graph binary : App {
  connector echo : Process {
    mode = job ; command = "cat"
    codec = bytes
    idempotent = true; behavior = deterministic
  }
  in -> echo -> out
  echo.err -> nothing
  echo.exit -> nothing
}
"#;
        let bytes = vec![0, 0xff, b'\n'];
        let (_, outputs, errors, observed) = run_submission(
            source,
            submission_data(Data::materialized(Value::Bytes(bytes.clone()))),
        );
        assert!(errors.is_empty());
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].data(), &Data::materialized(Value::Bytes(bytes)));
        one_exit(&observed, "Exited");
    }

    #[test]
    fn lines_framing_publishes_one_value_per_line() {
        let source = r#"
graph lines : App {
  connector child : Process {
    mode = job ; command = "printf"
    args = ["first\nsecond\n"]
    codec = lines
    idempotent = true; behavior = deterministic
  }
  in -> child -> out
  child.err -> nothing
  child.exit -> nothing
}
"#;
        let (_, outputs, errors, observed) = run_submission(
            source,
            submission_data(Data::materialized(Value::String(String::from("unused")))),
        );
        assert!(errors.is_empty());
        assert_eq!(outputs.len(), 2);
        assert_eq!(
            outputs[0].data(),
            &Data::materialized(Value::String(String::from("first")))
        );
        assert_eq!(
            outputs[1].data(),
            &Data::materialized(Value::String(String::from("second")))
        );
        one_exit(&observed, "Exited");
    }

    #[test]
    fn process_applies_the_resolved_working_directory_and_environment() {
        let source = r#"
graph configured : App {
  connector child : Process {
    mode = job ; command = "sh"
    args = ["-c", "printf '%s:%s\\n' \"$RASTOK_PROCESS_PROBE\" \"$PWD\""]
    cwd = "/"
    env = { "RASTOK_PROCESS_PROBE": "bound" }
    codec = lines
    idempotent = true; behavior = deterministic
  }
  in -> child -> out
  child.err -> nothing
  child.exit -> nothing
}
"#;
        let (_, outputs, errors, observed) = run_submission(
            source,
            submission_data(Data::materialized(Value::String(String::from("unused")))),
        );
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            outputs[0].data(),
            &Data::materialized(Value::String(String::from("bound:/")))
        );
        one_exit(&observed, "Exited");
    }

    #[test]
    fn stderr_bytes_framing_is_independent_of_the_data_codec() {
        let source = r#"
graph binary_err : App {
  connector child : Process {
    mode = job ; command = "sh"
    args = ["-c", "printf raw >&2"]
    codec = lines
    err_codec = bytes
    idempotent = true; behavior = deterministic
  }
  in -> child
  child.out -> nothing
  child.err -> nothing
  child.exit -> nothing
}
"#;
        let (_, outputs, errors, observed) = run_submission(
            source,
            submission_data(Data::materialized(Value::String(String::from("unused")))),
        );
        assert!(outputs.is_empty());
        assert_eq!(errors.len(), 1);
        assert_eq!(
            errors[0].data(),
            &Data::materialized(Value::Bytes(b"raw".to_vec()))
        );
        one_exit(&observed, "Exited");
    }

    #[test]
    fn two_real_runs_journal_identically() {
        let (once, first, _, _) = run(CAT_PROBE, "salut");
        let (twice, second, _, _) = run(CAT_PROBE, "salut");
        // Call closure instants may differ between physical runs. identity.md
        // §3 excludes them from causal comparison, not from recovery.
        assert_eq!(
            crate::golden::project(once.records()),
            crate::golden::project(twice.records())
        );
        assert_eq!(first, second);
    }

    #[test]
    fn stderr_and_a_nonzero_exit_are_independent_typed_ports() {
        let source = r#"
graph failing : App {
  connector boom : Process {
    mode = job ; command = "sh"
    args = ["-c", "echo broken >&2; exit 3"]
    codec = lines
    idempotent = true; behavior = deterministic
  }

  operator shout {
    input in: struct { text: string }
    on in { out = data.text }
  }

  in -> shout -> boom -> out
  boom.err -> nothing
  boom.exit -> nothing
}
"#;
        let (_, outputs, errors, observed) = run(source, "salut");
        assert!(outputs.is_empty());
        assert_eq!(errors.len(), 1);
        assert_eq!(
            errors[0].data(),
            &Data::materialized(Value::String(String::from("broken")))
        );
        let exit = one_exit(&observed, "Exited");
        assert_eq!(exit[0], (String::from("exit_code"), Value::Int(3)));
    }

    #[test]
    fn an_unknown_binary_is_a_typed_spawn_failure() {
        let source = r#"
graph missing : App {
  connector ghost : Process {
    mode = job ; command = "/nonexistent/rastok-no-such-binary"
    codec = lines
    idempotent = true; behavior = deterministic
  }

  operator shout {
    input in: struct { text: string }
    on in { out = data.text }
  }

  in -> shout -> ghost -> out
  ghost.err -> nothing
  ghost.exit -> nothing
}
"#;
        let (_, outputs, errors, observed) = run(source, "salut");
        assert!(outputs.is_empty());
        assert!(errors.is_empty());
        one_exit(&observed, "SpawnFailed");
    }

    #[test]
    fn a_mute_child_is_killed_at_its_declared_budget() {
        // The harness maps the wall clock onto the virtual clock, so
        // the scheduler's budget expires for real and cancel kills
        // the mute child.
        let source = r#"
graph mute : App {
  connector hang : Process {
    mode = job ; command = "sh"
    args = ["-c", "sleep 30"]
    codec = lines
    idempotent = true; behavior = deterministic
    timeout = duration("200ms")
  }

  operator shout {
    input in: struct { text: string }
    on in { out = data.text }
  }

  in -> shout -> hang -> out
  hang.err -> nothing
  hang.exit -> nothing
}
"#;
        let started = std::time::Instant::now();
        let (journal, outputs, errors, observed) = run(source, "salut");
        assert!(outputs.is_empty());
        assert!(errors.is_empty());
        one_exit(&observed, "TimeoutExpired");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the budget actually fired"
        );
        // The scheduler constructed it: the closure is a Timeout fact,
        // never a driver-fabricated failure response.
        assert!(journal.records().iter().any(|record| matches!(
            record,
            Record::Egress(crate::journal::EgressRecord::Call(o))
                if matches!(o.status, CallStatus::Closed(crate::journal::Closure::Timeout))
        )));
    }

    #[test]
    #[cfg(unix)]
    fn repeated_cancellation_does_not_signal_a_reused_process_group() {
        use std::os::unix::process::CommandExt as _;
        let compilation = compile(&[CAT_PROBE], &ContractCatalog::try_m0().unwrap()).unwrap();
        let mut driver = Process::try_new(&compilation.plan).unwrap();
        let call_id =
            crate::connector::exchange::CallId::new(crate::envelope::Id::from_bytes([1; 16]));
        let waiting_child = || {
            Command::new("cat")
                .stdin(Stdio::piped())
                .process_group(0)
                .spawn()
                .unwrap()
        };
        driver.runs.push(Run {
            call_id,
            codec: crate::connector::stdlib::RequestCodec::Lines,
            err_codec: crate::connector::stdlib::RequestCodec::Lines,
            child: waiting_child(),
            chunks: std::sync::mpsc::channel().1,
            capture: Capture::new(1024),
            exit: None,
            group_killed: false,
        });
        driver.cancel(&call_id);
        assert!(driver.runs[0].child.try_wait().unwrap().is_some());
        // Simulate the OS reusing a reaped group's number while the old
        // Call still awaits its pipe EOFs. Both groups belong to this test.
        driver.runs[0].child = waiting_child();
        driver.cancel(&call_id);
        let successor = &mut driver.runs[0].child;
        let status = successor.try_wait().unwrap();
        drop(successor.stdin.take());
        successor.wait().unwrap();
        assert!(status.is_none(), "the same Call signalled a second group");
    }

    #[test]
    fn bounded_closing_observes_the_real_process_exit_after_cancel() {
        let source = r#"
graph closing : App {
  lifetime = { kind = age ; max = duration("50ms") }
  closing = { drain_for = duration("50ms") ; settle_for = duration("2s") }

  connector hang : Process {
    mode = job ; command = "sh"
    args = ["-c", "sleep 30"]
    codec = lines
    idempotent = true; behavior = deterministic
  }

  operator shout {
    input in: struct { text: string }
    on in { out = data.text }
  }

  in -> shout -> hang -> out
  hang.err -> nothing
  hang.exit -> nothing
}
"#;
        let started = std::time::Instant::now();
        let (journal, outputs, errors, observed) = run(source, "salut");
        assert!(outputs.is_empty());
        assert!(errors.is_empty());
        let exit = one_exit(&observed, "Exited");
        assert_eq!(exit[0], (String::from("exit_code"), Value::Int(-1)));
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the instance drain cancelled the real process group"
        );
        assert!(journal.records().iter().any(|record| matches!(
            record,
            Record::Egress(crate::journal::EgressRecord::Call(outbound))
                if matches!(outbound.status, CallStatus::Closed(crate::journal::Closure::Response(_)))
        )));
        assert!(journal.records().iter().all(|record| !matches!(
            record,
            Record::Egress(crate::journal::EgressRecord::Call(outbound))
                if outbound.status == CallStatus::Abandoned
        )));
    }

    #[test]
    fn a_leaders_exit_terminates_its_group_without_any_timeout() {
        // The eighth review's repro: the leader exits immediately, a
        // background descendant inherits the pipes, and NO budget is
        // declared. "stdout complete at exit" means the job is over —
        // the group dies at the exit and the reply arrives without
        // waiting on anyone.
        let source = r#"
graph orphaning : App {
  connector fork : Process {
    mode = job ; command = "sh"
    args = ["-c", "echo done; sleep 30 & exit 0"]
    codec = lines
    idempotent = true; behavior = deterministic
  }

  operator shout {
    input in: struct { text: string }
    on in { out = data.text }
  }

  in -> shout -> fork -> out
  fork.err -> nothing
  fork.exit -> nothing
}
"#;
        let started = std::time::Instant::now();
        let (_, outputs, errors, observed) = run(source, "salut");
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            outputs[0].data(),
            &Data::materialized(Value::String(String::from("done")))
        );
        one_exit(&observed, "Exited");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the group died at the leader's exit; nothing waited on the descendant"
        );
    }

    #[test]
    fn a_descendant_holding_the_pipes_cannot_wedge_the_cap() {
        // The sixth review's hang: the direct child dies, its
        // descendant keeps the pipes open. The cap must fire from
        // the collected bytes without waiting on any pipe.
        let source = r#"
graph wedge : App {
  connector leaky : Process {
    mode = job ; command = "sh"
    args = ["-c", "head -c 51 /dev/zero; sleep 30"]
    codec = lines
    idempotent = true; behavior = deterministic
    max_output = "50B"
    timeout = duration("15s")
  }

  operator shout {
    input in: struct { text: string }
    on in { out = data.text }
  }

  in -> shout -> leaky -> out
  leaky.err -> nothing
  leaky.exit -> nothing
}
"#;
        let started = std::time::Instant::now();
        let (_, outputs, errors, observed) = run(source, "salut");
        assert!(outputs.is_empty());
        assert!(errors.is_empty());
        one_exit(&observed, "OutputOverflow");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the cap is a hard guarantee, not a hope"
        );
    }

    #[test]
    fn a_stderr_flood_cannot_deadlock_the_pipes() {
        // 200 KiB of stderr overflows the OS pipe buffer: without a
        // concurrent drain the child blocks before closing stdout.
        let source = r#"
graph flood : App {
  connector noisy : Process {
    mode = job ; command = "sh"
    args = ["-c", "head -c 200000 /dev/zero >&2; echo done"]
    codec = lines
    idempotent = true; behavior = deterministic
    timeout = duration("30s")
  }

  operator shout {
    input in: struct { text: string }
    on in { out = data.text }
  }

  in -> shout -> noisy -> out
  noisy.err -> nothing
  noisy.exit -> nothing
}
"#;
        let (_, outputs, errors, observed) = run(source, "salut");
        assert_eq!(errors.len(), 1, "stderr is ordinary output");
        assert_eq!(
            outputs[0].data(),
            &Data::materialized(Value::String(String::from("done")))
        );
        one_exit(&observed, "Exited");
    }

    #[test]
    fn the_declared_output_cap_is_enforced() {
        let source = r#"
graph capped : App {
  connector wide : Process {
    mode = job ; command = "sh"
    args = ["-c", "head -c 100 /dev/zero"]
    codec = lines
    idempotent = true; behavior = deterministic
    max_output = "50B"
  }

  operator shout {
    input in: struct { text: string }
    on in { out = data.text }
  }

  in -> shout -> wide -> out
  wide.err -> nothing
  wide.exit -> nothing
}
"#;
        let (_, outputs, errors, observed) = run(source, "salut");
        assert!(outputs.is_empty());
        assert!(errors.is_empty());
        one_exit(&observed, "OutputOverflow");
    }

    #[test]
    fn a_stderr_flood_counts_against_the_aggregate_budget() {
        // D-2026-08-12-1 (review round): max_output is the AGGREGATE
        // capture budget — stderr crossing it is the SAME typed
        // verdict ({limit, reason} — no stream, no size: no
        // journaled thread race); bytes are never silently dropped.
        let source = r#"
graph hoarse : App {
  connector noisy : Process {
    mode = job ; command = "sh"
    args = ["-c", "head -c 100 /dev/zero >&2; echo done"]
    codec = lines
    idempotent = true; behavior = deterministic
    max_output = "50B"
    timeout = duration("15s")
  }

  operator shout {
    input in: struct { text: string }
    on in { out = data.text }
  }

  in -> shout -> noisy -> out
  noisy.err -> nothing
  noisy.exit -> nothing
}
"#;
        let (_, outputs, errors, observed) = run(source, "salut");
        assert!(outputs.is_empty(), "{outputs:?}");
        assert!(errors.is_empty());
        let detail = one_exit(&observed, "OutputOverflow");
        // No `stream`, no byte-count: the two pumps have no total
        // order, and the journal must not record a thread race —
        // the payload carries the declared limit and the reason.
        assert!(!detail.iter().any(|(name, _)| name == "stream"));
        assert!(
            detail
                .iter()
                .any(|(name, value)| name == "limit" && *value == Value::Uint(50))
        );
        assert!(detail.iter().any(|(name, value)| {
            name == "reason" && *value == Value::Enum(String::from("Budget"))
        }));
    }

    #[test]
    fn an_unframeable_request_never_reaches_the_call_boundary() {
        // B2 resolves the whole route to `string`: a structured ingress
        // refuses at the final pin before any mailbox or EGRESS fact.
        // The Driver-level framing refusal remains a defence for forged
        // plans, not a state a checked graph can normally reach.
        let source = r#"
graph unframeable : App {
  connector echo : Process {
    mode = job ; command = "cat"
    codec = lines
    idempotent = true; behavior = deterministic
  }

  operator shout {
    on in { out = . }
  }

  in -> shout -> echo -> out
  echo.err -> nothing
  echo.exit -> nothing
}
"#;
        let compilation = compile(
            &[source],
            &ContractCatalog::try_m0().expect("the standard catalogue holds"),
        )
        .expect("the route resolves to string");
        let mut journal = MemJournal::new(GraphVersion(1));
        let mut execution = Execution::new(&compilation.plan, GraphVersion(1));
        assert!(
            execution
                .accept_input(&mut journal, submission("salut"))
                .is_err(),
            "a struct cannot enter a string route"
        );
        assert!(journal.records().is_empty(), "nothing was journaled");
    }

    /// A scripted reader for the pump seam: each step answers one
    /// `read` call.
    struct ScriptedRead(std::vec::IntoIter<Result<Vec<u8>, std::io::ErrorKind>>);

    impl Read for ScriptedRead {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            match self.0.next() {
                None => Ok(0),
                Some(Ok(bytes)) => {
                    buffer[..bytes.len()].copy_from_slice(&bytes);
                    Ok(bytes.len())
                }
                Some(Err(kind)) => Err(std::io::Error::from(kind)),
            }
        }
    }

    #[test]
    fn the_pump_retries_interrupted_and_reports_read_failures() {
        // Interrupted, then bytes, then EOF: the bytes survive.
        let (sender, receiver) = std::sync::mpsc::sync_channel(8);
        poll_pipe(
            ScriptedRead(
                vec![Err(std::io::ErrorKind::Interrupted), Ok(b"ok".to_vec())].into_iter(),
            ),
            &sender,
            Chunk::Out,
            Chunk::OutEof,
        );
        let chunks: Vec<Chunk> = receiver.try_iter().collect();
        assert!(matches!(&chunks[0], Chunk::Out(bytes) if bytes == b"ok"));
        assert!(matches!(chunks[1], Chunk::OutEof));
        // A definitive error: ReadFailed travels as its own fact,
        // THEN the stream closes.
        let (sender, receiver) = std::sync::mpsc::sync_channel(8);
        poll_pipe(
            ScriptedRead(
                vec![Ok(b"partial".to_vec()), Err(std::io::ErrorKind::BrokenPipe)].into_iter(),
            ),
            &sender,
            Chunk::Out,
            Chunk::OutEof,
        );
        let chunks: Vec<Chunk> = receiver.try_iter().collect();
        assert!(matches!(&chunks[0], Chunk::Out(bytes) if bytes == b"partial"));
        assert!(matches!(chunks[1], Chunk::ReadFailed));
        assert!(matches!(chunks[2], Chunk::OutEof));
    }

    #[test]
    fn the_capture_verdict_is_priority_not_arrival_order() {
        // The reducer's rule (D-2026-08-12-1, review round): among
        // the terminal facts observed up to the tripping drain,
        // OutputOverflow outranks CaptureFailed — whichever order
        // the two pumps delivered them in.
        let both_orders = [
            [Chunk::ReadFailed, Chunk::Out(vec![0u8; 64])],
            [Chunk::Out(vec![0u8; 64]), Chunk::ReadFailed],
        ];
        for chunks in both_orders {
            let mut capture = Capture::new(50);
            for chunk in chunks {
                capture.absorb(chunk);
            }
            assert!(
                matches!(
                    capture.verdict(),
                    Some(ProcessFailure::OutputOverflow {
                        limit: 50,
                        reason: OutputOverflowReason::Budget,
                    })
                ),
                "priority decides, never arrival order"
            );
        }
        // A read loss alone IS the verdict.
        let mut capture = Capture::new(50);
        capture.absorb(Chunk::ReadFailed);
        assert!(matches!(
            capture.verdict(),
            Some(ProcessFailure::CaptureFailed)
        ));
        // Under budget, no verdict.
        let mut capture = Capture::new(50);
        capture.absorb(Chunk::Out(vec![0u8; 10]));
        assert_eq!(capture.verdict(), None);
        // FULL priority: Budget > Capacity in BOTH orders — the
        // budget verdict is deterministic in the totals, so a later
        // budget crossing UPGRADES an earlier capacity refusal.
        let mut capture = Capture::new(50);
        capture.capacity_refused = true;
        capture.absorb(Chunk::Out(vec![0u8; 10]));
        assert!(matches!(
            capture.verdict(),
            Some(ProcessFailure::OutputOverflow {
                reason: OutputOverflowReason::Capacity,
                ..
            })
        ));
        capture.absorb(Chunk::Err(vec![0u8; 64]));
        assert!(
            matches!(
                capture.verdict(),
                Some(ProcessFailure::OutputOverflow {
                    reason: OutputOverflowReason::Budget,
                    ..
                })
            ),
            "Budget upgrades Capacity, whatever the order"
        );
        let mut capture = Capture::new(50);
        capture.absorb(Chunk::Out(vec![0u8; 64]));
        capture.capacity_refused = true;
        capture.absorb(Chunk::Err(vec![0u8; 8]));
        assert!(matches!(
            capture.verdict(),
            Some(ProcessFailure::OutputOverflow {
                reason: OutputOverflowReason::Budget,
                ..
            })
        ));
    }

    #[test]
    fn every_driver_terminal_inhabits_process_exit() {
        let ty = crate::connector::stdlib::process_exit_type().expect("ProcessExit is canonical");
        let failures = [
            ProcessFailure::SpawnFailed {
                message: String::new(),
            },
            ProcessFailure::DecodeFailed {
                message: String::new(),
                line: None,
            },
            ProcessFailure::CaptureFailed,
            ProcessFailure::OutputOverflow {
                limit: 50,
                reason: OutputOverflowReason::Budget,
            },
        ];
        for failure in failures {
            let completion = failure.into_completion();
            assert_eq!(completion.outputs().len(), 1);
            let Data::Materialized(value) = &completion.outputs()[0].data else {
                panic!("ProcessExit is materialized");
            };
            assert!(ty.accepts(value), "{value:?} must inhabit {ty}");
        }
    }

    /// The framing table of D-2026-08-11-1, exactly: empty stdout
    /// is the empty array, a lone `\n` is one empty line and
    /// refuses, JSON's own whitespace alphabet pads a line and
    /// nothing else does.
    #[test]
    fn the_jsonl_framing_table_holds() {
        use rastok_core::envelope::Value;
        assert_eq!(super::decode_jsonl(""), Ok(vec![]), "empty stdout");
        assert!(
            super::decode_jsonl("\n").is_err(),
            "a lone newline is one EMPTY line, refused — never silently lost"
        );
        assert_eq!(super::decode_jsonl("1\n"), Ok(vec![Value::Int(1)]));
        assert!(
            super::decode_jsonl("1\n\n").is_err(),
            "an interior empty line refuses"
        );
        assert_eq!(
            super::decode_jsonl("1 \t\r\n"),
            Ok(vec![Value::Int(1)]),
            "JSON's whitespace pads a line"
        );
        assert!(
            super::decode_jsonl("1\u{a0}\n").is_err(),
            "a non-breaking space is trailing content, not padding"
        );
    }
}
