//! Hosted control of one execution, its journal and its bound Drivers.
//!
//! The CLI supplies input and logical time; the Lab supplies authored actions.
//! Neither owns a second execution loop. Real Drivers and scripted Drivers
//! retain their established polling order: hosted processing admits a bounded
//! batch before running ready work, while the Lab admits one proposal between
//! batches. Interactive polling settles the preceding writes before offering
//! the next scripted frame. Those orders are observable in the journal.
//!
//! This module adds no thread, clock or scheduler. The semantic transitions
//! remain in `rastok-core`; presentation and recording remain with the caller.

use crate::connector::driver::DriverRouteError;
use crate::connector::drivers::{InboundPollError, RuntimeDrivers};
use crate::connector::exchange::IngressAdmission;
use crate::connector::exchange::IngressProposal;
use crate::connector::exchange::IngressRejection;
use crate::deployment::BootBindings;
use crate::envelope::Id;
use crate::journal::MemJournal;
use crate::plan::{GraphVersion, SemanticHash, ValidatedExecutionPlan};
use crate::runtime::execution::{Execution, ExecutionFault, PollReport, TimeAdvance};
use std::task::Poll;

/// Failure at a hosted execution boundary. Processing can commit earlier
/// transactions before failing; the caller must inspect the journal rather
/// than infer rollback from this result.
#[derive(Debug)]
pub enum Error {
    /// Preparing or committing ready work failed.
    Step(ExecutionFault),
    /// Polling outbound observations failed.
    Poll(ExecutionFault),
    /// An inbound Driver or its admission failed.
    Ingress(InboundPollError),
    /// Routing an inbound Call response or terminal observation failed.
    Driver(DriverRouteError),
    /// The Lab's authored proposal was refused, not left pending.
    RejectedIngress(IngressRejection),
    /// A scripted source supplied an uncorrelated or duplicate terminal.
    UncorrelatedTerminal,
    /// A scripted source terminal contradicted its resolved Contract.
    TerminalContract(String),
    /// Scripted work did not become idle within the bounded run.
    NotSettled,
}

impl core::fmt::Display for Error {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Step(error) | Self::Poll(error) => error.fmt(formatter),
            Self::Ingress(error) => error.fmt(formatter),
            Self::Driver(error) => error.fmt(formatter),
            Self::RejectedIngress(reason) => write!(
                formatter,
                "the source proposal was refused before admission: {reason:?}"
            ),
            Self::UncorrelatedTerminal => {
                formatter.write_str("the Lab source reported an uncorrelated or duplicate terminal")
            }
            Self::TerminalContract(reason) => write!(
                formatter,
                "the source terminal violates its Contract: {reason}"
            ),
            Self::NotSettled => {
                formatter.write_str("execution did not become idle within 64 Driver polling passes")
            }
        }
    }
}

impl std::error::Error for Error {}

/// Lifetime of boundary outputs and optional envelope views during [`Worker::run`].
/// Neither choice changes journal retention.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ViewRetention {
    /// Preserve the full history for inspection.
    #[default]
    History,
    /// Each successful checkpoint consumes the batch it just saw.
    UntilCheckpoint,
}

/// Which committed facts the host will need after a successful checkpoint.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum JournalRetention {
    /// Keep a replayable prefix, including all past checkpoints.
    #[default]
    Complete,
    /// Keep only operational dependencies. The host must take any archive
    /// from the new records during the checkpoint, not after shutdown.
    Live,
}

/// The supervision plane's services to one Worker during [`Worker::run`]:
/// logical time, non-blocking App input, a checkpoint after each successful
/// processing pass and the waiting policy. It does not model a machine, its
/// placement or a lease: `Host` keeps the specification's clustered meaning.
/// The CLI implements these services with OS resources; a test supplies
/// deterministic inputs without a clock or I/O.
pub trait Supervision {
    /// Input or presentation failure, kept in the supervision's own error type.
    type Error;

    /// Current logical time in signed nanoseconds, supplied explicitly.
    fn logical_time(&mut self) -> crate::time::LogicalTime;

    /// Non-blocking App input: `Pending` means listen again later,
    /// `Ready(None)` means this input source has ended, not that the graph
    /// or its Connector sources have closed.
    ///
    /// # Errors
    /// The supervision could not read its next input.
    fn poll_input(&mut self) -> Result<Poll<Option<IngressProposal>>, Self::Error>;

    /// Reports Driver rejections before the subsequent ready-work pass.
    fn observe_poll(&mut self, _report: &PollReport) {}

    /// Choose whether a successful checkpoint consumes its presentation data.
    /// Failed checkpoints leave both collections untouched.
    fn view_retention(&self) -> ViewRetention {
        ViewRetention::History
    }

    /// The Lab and existing Rust hosts retain their complete history.
    fn journal_retention(&self) -> JournalRetention {
        JournalRetention::Complete
    }

    /// Observes a successful processing pass. The supervision may record the
    /// committed prefix and display new outputs; neither is a transaction.
    ///
    /// # Errors
    /// Recording or another supervision-side observation failed.
    fn checkpoint(
        &mut self,
        execution: &Execution<'_>,
        journal: &MemJournal,
    ) -> Result<(), Self::Error>;

    /// Waits before polling again when no input or Driver progress occurred.
    /// This does not advance logical time inside the Worker.
    fn wait(&mut self);
}

/// The stage at which continuous execution failed. In particular,
/// `Processing` can leave committed records which the caller must still save;
/// a failure never implies rollback of the preceding journal prefix.
#[derive(Debug)]
pub enum RunError<E> {
    /// Applying the supervision-supplied logical instant failed.
    Advance(ExecutionFault),
    /// Reading an App input failed before admission.
    Input(E),
    /// An App proposal could not be admitted.
    Admission(ExecutionFault),
    /// Driver polling or execution failed after earlier work may have committed.
    Processing(Error),
    /// Saving or displaying the committed prefix failed.
    Checkpoint(E),
}

impl<E: core::fmt::Display> core::fmt::Display for RunError<E> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Advance(error) => error.fmt(formatter),
            Self::Input(error) | Self::Checkpoint(error) => error.fmt(formatter),
            Self::Admission(error) => write!(formatter, "the submission was refused: {error}"),
            Self::Processing(error) => error.fmt(formatter),
        }
    }
}

impl<E: core::fmt::Debug + core::fmt::Display> std::error::Error for RunError<E> {}

/// Distinguishes the hosted polling/wait policy from a change in available
/// work. A pending ingress counts as activity for the continuous run,
/// but must not keep `run_until_idle` busy. Rejected observations, conversely,
/// consume Driver work without necessarily appending a journal record.
#[derive(Default)]
struct PollProgress {
    host_activity: bool,
    work_changed: bool,
}

/// One single-threaded hosted execution. Driver binding is completed by the
/// caller before construction; the Worker then creates the journal and live
/// state with the same deployment attestation and logical starting instant.
#[derive(Debug)]
pub struct Worker<'plan> {
    execution: Execution<'plan>,
    journal: MemJournal,
    drivers: RuntimeDrivers<'plan>,
    #[cfg(test)]
    history_releases: usize,
}

impl<'plan> Worker<'plan> {
    /// Creates the execution and its journal after Driver binding has succeeded.
    /// `hash` is required for Retry, as enforced by execution admission. The
    /// Lab's plan-only API can omit it for plans without Retry.
    #[must_use]
    pub fn new(
        plan: &'plan ValidatedExecutionPlan,
        hash: Option<SemanticHash>,
        version: GraphVersion,
        origin: crate::time::Timestamp,
        boot: Option<&BootBindings>,
        drivers: RuntimeDrivers<'plan>,
    ) -> Self {
        let journal = boot.map_or_else(
            || MemJournal::new_with_origin(version, origin),
            |boot| MemJournal::new_with_deployment(version, origin, boot.attestation().clone()),
        );
        let execution = hash.map_or_else(
            || {
                boot.map_or_else(
                    || Execution::new_at(plan, version, origin, crate::time::LogicalTime::ZERO),
                    |boot| {
                        Execution::new_at_with_deployment(
                            plan,
                            version,
                            origin,
                            crate::time::LogicalTime::ZERO,
                            boot,
                        )
                    },
                )
            },
            |hash| {
                Execution::new_program(
                    plan,
                    hash,
                    version,
                    origin,
                    crate::time::LogicalTime::ZERO,
                    boot,
                )
            },
        );
        Self {
            execution,
            journal,
            drivers,
            #[cfg(test)]
            history_releases: 0,
        }
    }

    /// Opt this host into the execution's ordered history of port observations.
    /// See [`Execution::enable_envelope_views`].
    pub fn enable_envelope_views(&mut self) {
        self.execution.enable_envelope_views();
    }

    /// Read-only live execution, including its detached inspection views.
    #[must_use]
    pub const fn execution(&self) -> &Execution<'plan> {
        &self.execution
    }

    /// Take the boundary outputs since the previous batch. For hosts that
    /// drive their own loop. See [`Execution::take_outputs`].
    #[must_use]
    pub fn take_outputs(&mut self) -> Vec<crate::runtime::execution::BoundaryOutput> {
        self.execution.take_outputs()
    }

    /// Take the current observation batch without changing the observation
    /// policy. See [`Execution::take_envelope_views`].
    #[must_use]
    pub fn take_envelope_views(
        &mut self,
    ) -> Vec<crate::runtime::execution::inspection::EnvelopeView> {
        self.execution.take_envelope_views()
    }

    /// The authoritative journal. After a live checkpoint this is no longer
    /// a replayable prefix. Use [`MemJournal::records_since`] for streaming.
    #[must_use]
    pub const fn journal(&self) -> &MemJournal {
        &self.journal
    }

    /// Whether source Drivers require continued polling after App input ends.
    #[must_use]
    pub fn has_runnable_inbound(&self) -> bool {
        self.drivers.has_runnable_inbound()
    }

    /// Admits one App input using this Worker's journal.
    ///
    /// # Errors
    /// The same pre-commit refusals as [`Execution::accept_input`].
    pub fn accept_input(&mut self, proposal: IngressProposal) -> Result<Id, ExecutionFault> {
        self.execution.accept_input(&mut self.journal, proposal)
    }

    /// Applies an explicit logical time advance, including due work.
    ///
    /// # Errors
    /// The same refusals as [`Execution::advance_to`]; earlier work may commit.
    pub fn advance_to(&mut self, target: crate::time::LogicalTime) -> Result<(), ExecutionFault> {
        self.execution
            .advance_to(&mut self.journal, &mut self.drivers, target)
    }

    /// Advances one transition of the Lab's suspended logical-time action.
    pub(crate) fn advance_once(&mut self, advance: &mut TimeAdvance) -> Result<bool, Error> {
        loop {
            if advance.poll_ingress(|| self.poll_inbound())? {
                return Ok(true);
            }
            let progressed = advance
                .advance_once(&mut self.execution, &mut self.journal, &mut self.drivers)
                .map_err(Error::Step)?;
            // The debugger counts returned transitions. An empty ingress
            // poll must not create a step with no visible change.
            if !advance.can_poll_ingress() {
                return Ok(progressed);
            }
        }
    }

    /// Performs at most one ready execution step, without polling the world.
    /// The caller can inspect the resulting prefix before continuing.
    ///
    /// # Errors
    /// The same transaction refusals as [`Execution::step_with_drivers`].
    pub fn step(&mut self) -> Result<bool, ExecutionFault> {
        self.execution
            .step_with_drivers(&mut self.journal, &mut self.drivers)
    }

    /// Drives the hosted execution continuously. Unlike [`Self::run_until_idle`],
    /// this keeps listening when App input is pending or a source Driver is
    /// bound, and waits for open Calls and Sessions after App input ends.
    /// The supervision supplies time, input and the waiting policy; no thread is added.
    ///
    /// Returns after App input ends, no source Driver needs polling and no
    /// Call or Session remains open, following the CLI's completion rule.
    /// Returning does not close instances or release Drivers; [`Self::shutdown`]
    /// releases host resources explicitly.
    ///
    /// # Errors
    /// Input, admission, time advance, execution or a supervision checkpoint failed.
    /// An unsuccessful checkpoint does not release its batch.
    pub fn run<S: Supervision>(&mut self, supervision: &mut S) -> Result<(), RunError<S::Error>> {
        let polls_inbound = self.has_runnable_inbound();
        let mut input_open = true;
        // Releasing history changes the retained length, not the absolute
        // commit position. Idle polls need no new scan of the live instances.
        let mut released_at = None;
        loop {
            let mut progressed = false;
            let target = supervision.logical_time();
            if target > self.execution.logical_time() {
                self.advance_to(target).map_err(RunError::Advance)?;
            }
            while input_open {
                match supervision.poll_input().map_err(RunError::Input)? {
                    Poll::Ready(Some(proposal)) => {
                        self.accept_input(proposal).map_err(RunError::Admission)?;
                        progressed = true;
                    }
                    Poll::Ready(None) => input_open = false,
                    Poll::Pending => break,
                }
            }
            progressed |= self
                .process_ready(|report| supervision.observe_poll(report))
                .map_err(RunError::Processing)?
                .host_activity;
            supervision
                .checkpoint(&self.execution, &self.journal)
                .map_err(RunError::Checkpoint)?;
            let committed = self.journal.committed_len();
            if supervision.journal_retention() == JournalRetention::Live
                && released_at != Some(committed)
            {
                self.execution
                    .release_history(&mut self.journal)
                    .map_err(|error| RunError::Processing(Error::Step(error)))?;
                released_at = Some(committed);
                #[cfg(test)]
                {
                    self.history_releases += 1;
                }
            }
            if supervision.view_retention() == ViewRetention::UntilCheckpoint {
                drop(self.take_outputs());
                drop(self.take_envelope_views());
            }
            if !input_open && !polls_inbound && !self.execution.has_open_obligations() {
                return Ok(());
            }
            if !progressed {
                supervision.wait();
            }
        }
    }

    /// Runs ready work and polls Drivers without waiting or advancing time.
    /// Returns when a complete pass makes no progress and leaves no ready
    /// execution work. A Driver's `Pending` proposal is not progress: its
    /// transport remains with that Driver until another call can admit it.
    ///
    /// Idle is not complete or stable: Calls, Sessions and future deadlines
    /// can remain open. The caller resumes after input, a Driver observation
    /// or an explicit time advance. An uninterrupted source need not go idle.
    ///
    /// This public control serves embedders with their own event loop, instead
    /// of delegating input, time and waiting to [`Self::run`] and a [`Supervision`].
    ///
    /// # Errors
    /// Admission, execution or Driver routing failed; earlier records stand.
    pub fn run_until_idle(&mut self, mut observe: impl FnMut(&PollReport)) -> Result<(), Error> {
        loop {
            let before = self.journal.records().len();
            let progress = self.process_ready(&mut observe)?;
            if !progress.work_changed
                && self.journal.records().len() == before
                && !self.execution.has_ready_work()
            {
                return Ok(());
            }
        }
    }

    /// Performs one bounded hosted polling pass. Report rejected observations
    /// before the final ready-work pass, even if that pass subsequently faults.
    ///
    /// # Errors
    /// Admission, execution or Driver routing failed; earlier records stand.
    fn process_ready(
        &mut self,
        mut observe: impl FnMut(&PollReport),
    ) -> Result<PollProgress, Error> {
        let mut progress = PollProgress::default();
        for _ in 0..64 {
            match self
                .drivers
                .poll_inbound(&mut self.execution, &mut self.journal)
                .map_err(Error::Ingress)?
            {
                Some(admission) => {
                    progress.host_activity = true;
                    progress.work_changed |= !matches!(admission, IngressAdmission::Pending);
                }
                None => break,
            }
        }
        self.execution
            .run_ready_with_drivers(&mut self.journal, &mut self.drivers)
            .map_err(Error::Step)?;
        let responses = self
            .drivers
            .poll_inbound_call_responses(&mut self.execution)
            .map_err(Error::Driver)?;
        let timeouts = self
            .drivers
            .poll_inbound_call_timeouts(&mut self.execution)
            .map_err(Error::Driver)?;
        let inbound_events = self
            .drivers
            .poll_inbound_call_events(&mut self.execution)
            .map_err(Error::Driver)?;
        let outbound = self
            .execution
            .poll_drivers(&mut self.journal, &mut self.drivers)
            .map_err(Error::Poll)?;
        observe(&outbound);
        let settled = responses.started > 0
            || timeouts.started > 0
            || inbound_events.queued > 0
            || outbound.settled > 0;
        progress.host_activity |= settled;
        progress.work_changed |= settled || !outbound.rejected.is_empty();
        self.execution
            .run_ready_with_drivers(&mut self.journal, &mut self.drivers)
            .map_err(Error::Step)?;
        Ok(progress)
    }

    /// Polls at a safe pause without starting a graph transaction. Complete
    /// the preceding scripted batch before admitting the next source frame,
    /// so WriteSettled stays before that frame in both batch and step modes.
    pub(crate) fn poll(&mut self, mut observe: impl FnMut(&PollReport)) -> Result<bool, Error> {
        let records_before = self.journal.records().len();
        let report = self
            .execution
            .poll_drivers(&mut self.journal, &mut self.drivers)
            .map_err(Error::Poll)?;
        let inbound = self.poll_inbound()?;
        observe(&report);
        // The report also includes observations retained during a time advance.
        // Their already-drained consequences are not another debugger step.
        // A newly retained response either records its closure/acknowledgement
        // or leaves an outcome ready for consumption (including Session exit).
        let settled = report.settled > 0
            && (self.journal.records().len() != records_before || self.execution.has_ready_work());
        Ok(inbound || settled || !report.rejected.is_empty())
    }

    /// Settles one authored action. The final ready-work pass still runs
    /// after the polling limit, so both exhaustion and a final-step fault can
    /// be reported, in that order. The error list preserves both faults.
    pub(crate) fn settle_action(
        &mut self,
        mut observe: impl FnMut(&PollReport),
    ) -> Result<(), Vec<Error>> {
        let mut rested = false;
        for _ in 0..64 {
            let inbound = match self.poll_inbound() {
                Ok(progressed) => progressed,
                Err(error) => return Err(vec![error]),
            };
            if let Err(error) = self
                .execution
                .run_ready_with_drivers(&mut self.journal, &mut self.drivers)
            {
                return Err(vec![Error::Step(error)]);
            }
            let report = match self
                .execution
                .poll_drivers(&mut self.journal, &mut self.drivers)
            {
                Ok(report) => report,
                Err(error) => return Err(vec![Error::Poll(error)]),
            };
            observe(&report);
            if report.settled == 0 && !inbound {
                rested = true;
                break;
            }
        }
        let mut errors = Vec::new();
        if !rested {
            errors.push(Error::NotSettled);
        }
        if let Err(error) = self
            .execution
            .run_ready_with_drivers(&mut self.journal, &mut self.drivers)
        {
            errors.push(Error::Step(error));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Offers one authored source proposal and its terminal observations.
    /// A pending proposal remains with the Driver under mailbox pressure.
    pub(crate) fn poll_inbound(&mut self) -> Result<bool, Error> {
        let admitted = match self
            .drivers
            .poll_inbound(&mut self.execution, &mut self.journal)
            .map_err(Error::Ingress)?
        {
            Some(IngressAdmission::Accepted(_)) => true,
            Some(IngressAdmission::Rejected(reason)) => return Err(Error::RejectedIngress(reason)),
            Some(IngressAdmission::Pending) | None => false,
        };
        let report = self
            .drivers
            .poll_inbound_call_events(&mut self.execution)
            .map_err(Error::Driver)?;
        if !report.uncorrelated.is_empty() || !report.discarded.is_empty() {
            return Err(Error::UncorrelatedTerminal);
        }
        if let Some((_, reason)) = report.rejected.first() {
            return Err(Error::TerminalContract(reason.clone()));
        }
        Ok(admitted || report.queued > 0)
    }

    /// Ends Worker control and releases the physical Drivers, returning the
    /// retained journal. Live checkpoints have already released past batches.
    /// This does not synthesize Closing, cancellation or terminal records:
    /// graph-level closure is explicit.
    #[must_use]
    pub fn shutdown(self) -> MemJournal {
        drop(self.drivers);
        self.journal
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connector::drivers::DriverRegistry;
    use crate::connector::exchange::EnvelopeDraft;
    use crate::connector::exchange::IngressProvenance;
    use crate::connector::exchange::IngressSequence;
    use crate::envelope::{Data, Namespace, Value};
    use crate::node;
    use std::collections::VecDeque;

    #[derive(Default)]
    struct TestSupervision {
        now: crate::time::LogicalTime,
        inputs: VecDeque<Poll<Option<IngressProposal>>>,
        checkpoints: Vec<usize>,
        retention: ViewRetention,
        journal_retention: JournalRetention,
        batch_sizes: Vec<(usize, usize)>,
        waits: usize,
        fail_checkpoint: bool,
    }

    impl Supervision for TestSupervision {
        type Error = &'static str;

        fn logical_time(&mut self) -> crate::time::LogicalTime {
            self.now
        }

        fn poll_input(&mut self) -> Result<Poll<Option<IngressProposal>>, Self::Error> {
            Ok(self.inputs.pop_front().unwrap_or(Poll::Ready(None)))
        }

        fn view_retention(&self) -> ViewRetention {
            self.retention
        }

        fn journal_retention(&self) -> JournalRetention {
            self.journal_retention
        }

        fn checkpoint(
            &mut self,
            execution: &Execution<'_>,
            journal: &MemJournal,
        ) -> Result<(), Self::Error> {
            if self.fail_checkpoint {
                return Err("recording failed");
            }
            self.batch_sizes
                .push((execution.outputs().len(), execution.envelope_views().len()));
            self.checkpoints.push(journal.records().len());
            Ok(())
        }

        fn wait(&mut self) {
            self.waits += 1;
            assert!(self.waits <= 3, "the test must not wait indefinitely");
            self.now = self.now + crate::time::Duration::from_nanoseconds(1_000_000_000);
        }
    }

    #[test]
    fn continuous_idle_scripted_and_step_controls_keep_the_same_journal() {
        let compilation = crate::compiler::compile(
            &[r#"graph app : App {
              input in: int
              output out: int
              operator count {
                input in: int
                output out: int
                var total: int = 0
                on in { total = total + data ; out = total }
              }
              in -> count -> out
            }"#],
            &crate::connector::contract::ContractCatalog::try_m0().unwrap(),
        )
        .unwrap();
        let plan = &compilation.plan;
        let version = GraphVersion(1);
        let drivers = || RuntimeDrivers::prepare(plan, &DriverRegistry::default()).unwrap();
        let new_worker = || {
            Worker::new(
                plan,
                Some(compilation.hash),
                version,
                crate::time::Timestamp::UNIX_EPOCH,
                None,
                drivers(),
            )
        };
        let mut hosted = new_worker();
        let mut continuous = new_worker();
        let mut idle = new_worker();
        let mut scripted = new_worker();
        let mut stepped = new_worker();
        let mut reference = Execution::new_program(
            plan,
            compilation.hash,
            version,
            crate::time::Timestamp::UNIX_EPOCH,
            crate::time::LogicalTime::from_nanoseconds(0),
            None,
        );
        let mut journal = MemJournal::new(version);
        for value in [1, 2, 3] {
            let proposal = IngressProposal {
                provenance: IngressProvenance::single(node::Path::new(["lab"]).unwrap()),
                draft: EnvelopeDraft {
                    port: node::Port::new("in").unwrap(),
                    data: Data::materialized(Value::Int(value)),
                    ext: Namespace::new(),
                },
                sequence: IngressSequence::Next,
                session: None,
            };
            let id = reference
                .accept_input(&mut journal, proposal.clone())
                .unwrap();
            assert_eq!(hosted.accept_input(proposal.clone()).unwrap(), id);
            assert_eq!(scripted.accept_input(proposal.clone()).unwrap(), id);
            assert_eq!(stepped.accept_input(proposal.clone()).unwrap(), id);
            assert_eq!(idle.accept_input(proposal.clone()).unwrap(), id);
            let mut supervision = TestSupervision {
                inputs: VecDeque::from([Poll::Ready(Some(proposal))]),
                ..TestSupervision::default()
            };
            continuous.run(&mut supervision).unwrap();
            assert_eq!(supervision.waits, 0);
            assert_eq!(supervision.checkpoints.len(), 1);
            idle.run_until_idle(|_| {}).unwrap();
            reference.run_ready(&mut journal).unwrap();
            hosted
                .process_ready(|report| assert_eq!(report, &PollReport::default()))
                .unwrap();
            assert!(
                scripted
                    .settle_action(|report| assert_eq!(report, &PollReport::default()))
                    .is_ok()
            );
            while stepped.step().unwrap() {}
            for worker in [&hosted, &continuous, &idle, &scripted, &stepped] {
                assert_eq!(worker.journal().records(), journal.records());
                assert_eq!(worker.execution().outputs(), reference.outputs());
                assert_eq!(worker.execution().inspection(), reference.inspection());
            }
        }
    }

    /// A bound Process that starts a Call but never provides a reply. The
    /// execution alone decides when its explicit timeout becomes due.
    struct SilentProcess(crate::connector::ContractId);

    impl crate::connector::drivers::DriverFactory for SilentProcess {
        fn name(&self) -> &str {
            "silent-process"
        }
        fn exchange(&self) -> crate::connector::ExchangeKind {
            crate::connector::ExchangeKind::Call
        }
        fn modes(&self) -> &[&str] {
            &["job"]
        }

        fn contract_id(&self) -> &crate::connector::ContractId {
            &self.0
        }

        fn roles(&self) -> crate::connector::ConnectorDirection {
            crate::connector::ConnectorDirection::Outbound
        }

        fn create<'plan>(
            &self,
            _: &'plan ValidatedExecutionPlan,
            _: &[node::Path],
        ) -> Result<
            Box<dyn crate::connector::driver::Driver + 'plan>,
            crate::connector::drivers::DriverFactoryError,
        > {
            Ok(Box::new(Self(self.0.clone())))
        }
    }

    impl crate::connector::driver::Driver for SilentProcess {
        fn inbound_role(&mut self) -> Option<&mut dyn crate::connector::driver::InboundRole> {
            None
        }

        fn outbound_role(&mut self) -> Option<&mut dyn crate::connector::driver::OutboundRole> {
            Some(self)
        }
    }

    impl crate::connector::driver::OutboundCall for SilentProcess {
        fn prepare_request(
            &mut self,
            _: &node::Path,
            data: &Data,
            _: &std::collections::BTreeMap<String, Value>,
        ) -> crate::connector::exchange::RequestPreparation {
            crate::connector::stdlib::prepare_process_request(
                crate::connector::stdlib::RequestCodec::Lines,
                data,
            )
        }

        fn scheduler_completion(
            &mut self,
            _: &node::Path,
            completion: crate::connector::exchange::SchedulerCompletion,
        ) -> crate::connector::exchange::Completion {
            crate::connector::stdlib::process_scheduler_completion(completion)
        }

        fn start(
            &mut self,
            _: &crate::connector::exchange::CallOpen,
            _: &crate::envelope::Envelope,
        ) -> crate::connector::exchange::CallStart {
            crate::connector::exchange::CallStart::Started
        }

        fn poll_responses(&mut self) -> Vec<crate::connector::exchange::CallResponse> {
            Vec::new()
        }
    }

    #[test]
    fn idle_returns_with_an_open_call_but_run_waits_after_input_ends() {
        let compilation = crate::compiler::compile(
            &[r#"graph app : App {
              input in: string
              output exit: variant
              connector call : Process {
                command = "cat"; codec = lines; behavior = deterministic
                timeout = duration("1s")
              }
              in -> call
              call.out -> nothing; call.err -> nothing; call.exit -> exit
            }"#],
            &crate::connector::contract::ContractCatalog::try_m0().unwrap(),
        )
        .unwrap();
        let registry = DriverRegistry::default()
            .try_with(Box::new(SilentProcess(
                crate::connector::ContractId::parse(crate::connector::stdlib::PROCESS_CONNECTOR_ID)
                    .unwrap(),
            )))
            .unwrap();
        let drivers = RuntimeDrivers::prepare(&compilation.plan, &registry).unwrap();
        let mut worker = Worker::new(
            &compilation.plan,
            Some(compilation.hash),
            GraphVersion(1),
            crate::time::Timestamp::UNIX_EPOCH,
            None,
            drivers,
        );
        worker
            .accept_input(IngressProposal {
                provenance: IngressProvenance::single(node::Path::new(["lab"]).unwrap()),
                draft: EnvelopeDraft {
                    port: node::Port::new("in").unwrap(),
                    data: Data::materialized(Value::String("request".into())),
                    ext: Namespace::new(),
                },
                sequence: IngressSequence::Next,
                session: None,
            })
            .unwrap();
        worker.run_until_idle(|_| {}).unwrap();
        assert!(worker.execution().has_open_obligations());
        assert!(!worker.execution().has_ready_work());
        assert!(!worker.execution().is_stable());
        assert_eq!(
            worker.execution().logical_time(),
            crate::time::LogicalTime::ZERO
        );
        let records = worker.journal().records().to_vec();
        worker.run_until_idle(|_| {}).unwrap();
        assert_eq!(worker.journal().records(), records);
        assert!(worker.execution().outputs().is_empty());

        let mut supervision = TestSupervision::default();
        worker.run(&mut supervision).unwrap();
        assert_eq!(supervision.waits, 1, "EOF must not abandon an open Call");
        assert_eq!(supervision.checkpoints.len(), 2);
        assert_eq!(
            worker.execution().logical_time(),
            crate::time::LogicalTime::from_nanoseconds(1_000_000_000)
        );
        assert!(!worker.execution().has_open_obligations());
        assert_eq!(worker.execution().outputs().len(), 1);
        assert_eq!(
            worker.execution().outputs()[0].envelope.data(),
            &Data::materialized(crate::connector::stdlib::ProcessExit::TimeoutExpired.into_value())
        );
    }

    #[test]
    fn pending_supervision_input_is_not_end_of_input() {
        let compilation = crate::compiler::compile(
            &["graph app : App { input in: int; output out: int; in -> out }"],
            &crate::connector::contract::ContractCatalog::try_m0().unwrap(),
        )
        .unwrap();
        let drivers =
            RuntimeDrivers::prepare(&compilation.plan, &DriverRegistry::default()).unwrap();
        let mut worker = Worker::new(
            &compilation.plan,
            Some(compilation.hash),
            GraphVersion(1),
            crate::time::Timestamp::UNIX_EPOCH,
            None,
            drivers,
        );
        let mut supervision = TestSupervision {
            inputs: VecDeque::from([
                Poll::Pending,
                Poll::Ready(Some(IngressProposal {
                    provenance: IngressProvenance::single(node::Path::new(["lab"]).unwrap()),
                    draft: EnvelopeDraft {
                        port: node::Port::new("in").unwrap(),
                        data: Data::materialized(Value::Int(42)),
                        ext: Namespace::new(),
                    },
                    sequence: IngressSequence::Next,
                    session: None,
                })),
            ]),
            ..TestSupervision::default()
        };
        worker.run(&mut supervision).unwrap();
        assert_eq!(supervision.waits, 1);
        assert_eq!(supervision.checkpoints.len(), 2);
        assert_eq!(
            worker.execution().logical_time(),
            crate::time::LogicalTime::from_nanoseconds(1_000_000_000)
        );
        assert_eq!(worker.execution().outputs().len(), 1);
        assert_eq!(
            worker.execution().outputs()[0].envelope.data(),
            &Data::materialized(Value::Int(42))
        );
    }

    #[test]
    fn streaming_run_retains_work_not_the_number_of_completed_requests() {
        let compilation = crate::compiler::compile(
            &[r#"graph app : App {
                input in: int; output out: int
                operator count {
                    input in: int; output out: int
                    var total: int = 0
                    on in { total = total + data; out = total }
                }
                in -> count -> out
            }"#],
            &crate::connector::contract::ContractCatalog::try_m0().unwrap(),
        )
        .unwrap();
        let plan = &compilation.plan;
        let mut worker = Worker::new(
            plan,
            Some(compilation.hash),
            GraphVersion(1),
            crate::time::Timestamp::UNIX_EPOCH,
            None,
            RuntimeDrivers::prepare(plan, &DriverRegistry::default()).unwrap(),
        );
        let mut host = TestSupervision {
            journal_retention: JournalRetention::Live,
            ..TestSupervision::default()
        };
        for n in 1..=256 {
            host.inputs.push_back(Poll::Ready(Some(IngressProposal {
                provenance: IngressProvenance::single(node::Path::new(["cli"]).unwrap()),
                draft: EnvelopeDraft {
                    port: node::Port::new("in").unwrap(),
                    data: Data::materialized(Value::Int(1)),
                    ext: Namespace::new(),
                },
                sequence: IngressSequence::Next,
                session: None,
            })));
            worker.run(&mut host).unwrap();
            let batch = worker.take_outputs();
            assert_eq!(batch.len(), 1);
            assert_eq!(batch[0].envelope.data(), &Data::materialized(Value::Int(n)));
        }
        assert!(
            host.checkpoints[255] <= host.checkpoints[1],
            "retained {} records at constant load, up from {}",
            host.checkpoints[255],
            host.checkpoints[1]
        );
        assert!(worker.journal().records().is_empty());
        assert_eq!(worker.journal().committed_len(), 514);
    }

    #[test]
    fn idle_checkpoints_do_not_rescan_live_history() {
        let compilation = crate::compiler::compile(
            &["graph app : App { input in: int; output out: int
                operator pass { on in { out = . } }
                in -> pass -> out }"],
            &crate::connector::contract::ContractCatalog::try_m0().unwrap(),
        )
        .unwrap();
        let plan = &compilation.plan;
        let mut worker = Worker::new(
            plan,
            Some(compilation.hash),
            GraphVersion(1),
            crate::time::Timestamp::UNIX_EPOCH,
            None,
            RuntimeDrivers::prepare(plan, &DriverRegistry::default()).unwrap(),
        );
        let input = Poll::Ready(Some(IngressProposal {
            provenance: IngressProvenance::single(node::Path::new(["cli"]).unwrap()),
            draft: EnvelopeDraft {
                port: node::Port::new("in").unwrap(),
                data: Data::materialized(Value::Int(1)),
                ext: Namespace::new(),
            },
            sequence: IngressSequence::Next,
            session: None,
        }));
        let mut host = TestSupervision {
            journal_retention: JournalRetention::Live,
            inputs: VecDeque::from([
                input.clone(),
                Poll::Pending,
                Poll::Pending,
                Poll::Pending,
                input,
                Poll::Pending,
                Poll::Pending,
            ]),
            ..TestSupervision::default()
        };
        worker.run(&mut host).unwrap();
        assert_eq!(host.waits, 3);
        assert_eq!(host.checkpoints.len(), 6);
        assert_eq!(worker.take_outputs().len(), 2);
        assert!(worker.journal().records().is_empty());
        assert_eq!(worker.history_releases, 2, "one scan per committed batch");
    }

    #[test]
    fn streaming_checkpoints_release_only_the_presented_batch() {
        let compilation = crate::compiler::compile(
            &["graph app : App { input in: int; output out: int
                operator pass { on in { out = . } }
                in -> pass -> out }"],
            &crate::connector::contract::ContractCatalog::try_m0().unwrap(),
        )
        .unwrap();
        let plan = &compilation.plan;
        let mut worker = Worker::new(
            plan,
            Some(compilation.hash),
            GraphVersion(1),
            crate::time::Timestamp::UNIX_EPOCH,
            None,
            RuntimeDrivers::prepare(plan, &DriverRegistry::default()).unwrap(),
        );
        worker.enable_envelope_views();
        let mut host = TestSupervision {
            retention: ViewRetention::UntilCheckpoint,
            ..TestSupervision::default()
        };
        for i in 0..128 {
            host.inputs.push_back(Poll::Ready(Some(IngressProposal {
                provenance: IngressProvenance::single(node::Path::new(["cli"]).unwrap()),
                draft: EnvelopeDraft {
                    port: node::Port::new("in").unwrap(),
                    data: Data::materialized(Value::Int(i)),
                    ext: Namespace::new(),
                },
                sequence: IngressSequence::Next,
                session: None,
            })));
            host.inputs.push_back(Poll::Pending);
        }
        worker.run(&mut host).unwrap();
        assert_eq!(host.batch_sizes.len(), 129);
        for size in &host.batch_sizes[..128] {
            assert_eq!(*size, (1, 2), "a checkpoint retained an earlier batch");
        }
        assert_eq!(host.batch_sizes[128], (0, 0));
        assert!(worker.execution().outputs().is_empty());
        assert!(worker.execution().envelope_views().is_empty());
    }

    #[test]
    fn run_faults_preserve_the_committed_prefix_and_the_failure_stage() {
        let compilation = crate::compiler::compile(
            &[r#"graph app : App {
              input in: int
              output out: int
              operator divide {
                input in: int; output out: int
                on in { out = 1 / data }
              }
              in -> divide -> out
            }"#],
            &crate::connector::contract::ContractCatalog::try_m0().unwrap(),
        )
        .unwrap();
        for (input, recording_fails) in [(0, false), (1, true)] {
            let drivers =
                RuntimeDrivers::prepare(&compilation.plan, &DriverRegistry::default()).unwrap();
            let mut worker = Worker::new(
                &compilation.plan,
                Some(compilation.hash),
                GraphVersion(1),
                crate::time::Timestamp::UNIX_EPOCH,
                None,
                drivers,
            );
            let mut supervision = TestSupervision {
                inputs: VecDeque::from([Poll::Ready(Some(IngressProposal {
                    provenance: IngressProvenance::single(node::Path::new(["lab"]).unwrap()),
                    draft: EnvelopeDraft {
                        port: node::Port::new("in").unwrap(),
                        data: Data::materialized(Value::Int(input)),
                        ext: Namespace::new(),
                    },
                    sequence: IngressSequence::Next,
                    session: None,
                }))]),
                retention: ViewRetention::UntilCheckpoint,
                journal_retention: JournalRetention::Live,
                fail_checkpoint: recording_fails,
                ..TestSupervision::default()
            };
            worker.enable_envelope_views();
            let error = worker.run(&mut supervision).unwrap_err();
            if recording_fails {
                assert!(matches!(error, RunError::Checkpoint("recording failed")));
                assert_eq!(worker.execution().outputs().len(), 1);
                assert_eq!(worker.execution().envelope_views().len(), 2);
            } else {
                assert!(matches!(error, RunError::Processing(Error::Step(_))));
                assert!(worker.execution().outputs().is_empty());
                assert!(worker.execution().has_ready_work());
            }
            assert!(supervision.checkpoints.is_empty());
            assert_eq!(supervision.waits, 0);
            assert!(
                worker
                    .journal()
                    .records()
                    .iter()
                    .any(|record| matches!(record, crate::journal::Record::Ingress(_))),
                "input admission remains committed even when later processing or recording fails"
            );
        }
    }

    #[test]
    fn a_fault_keeps_its_input_and_shutdown_adds_no_closure() {
        let compilation = crate::compiler::compile(
            &[r#"graph app : App {
              input in: int
              output out: int
              operator divide {
                input in: int
                output out: int
                on in { out = 1 / data }
              }
              in -> divide -> out
            }"#],
            &crate::connector::contract::ContractCatalog::try_m0().unwrap(),
        )
        .unwrap();
        let drivers =
            RuntimeDrivers::prepare(&compilation.plan, &DriverRegistry::default()).unwrap();
        let mut worker = Worker::new(
            &compilation.plan,
            Some(compilation.hash),
            GraphVersion(1),
            crate::time::Timestamp::UNIX_EPOCH,
            None,
            drivers,
        );
        worker.process_ready(|_| {}).unwrap();
        worker
            .accept_input(IngressProposal {
                provenance: IngressProvenance::single(node::Path::new(["lab"]).unwrap()),
                draft: EnvelopeDraft {
                    port: node::Port::new("in").unwrap(),
                    data: Data::materialized(Value::Int(0)),
                    ext: Namespace::new(),
                },
                sequence: IngressSequence::Next,
                session: None,
            })
            .unwrap();
        // Admission also creates lifecycle work. Advance it normally before
        // the faulting division, then compare that exact pre-commit prefix.
        for _ in 0..8 {
            let records = worker.journal().records().to_vec();
            let inspection = worker.execution().inspection();
            match worker.step() {
                Ok(true) => continue,
                Ok(false) => panic!("the admitted division must run"),
                Err(error) => assert!(matches!(error, ExecutionFault::Fault(_)), "{error}"),
            }
            assert_eq!(worker.journal().records(), records);
            assert_eq!(worker.execution().inspection(), inspection);
            assert!(worker.execution().has_ready_work());
            let journal = worker.shutdown();
            assert_eq!(
                journal.records(),
                records,
                "Worker shutdown is not instance.stop"
            );
            return;
        }
        panic!("the division must fault within its lifecycle and transaction steps");
    }
}
