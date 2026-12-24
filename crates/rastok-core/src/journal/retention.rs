//! An acknowledged batch can leave RAM without moving any causal position.
//! Older facts pinned by a live operation precede the next contiguous batch;
//! they are neither re-exported nor presented as a replayable prefix.

use super::*;

#[derive(Debug)]
pub(super) struct Checkpoint {
    released: usize,
    pinned: usize,
    commands: Option<instance_stop::InstanceCommandView>,
    pub(super) parents: BTreeMap<instance::Generation, instance::Generation>,
}

/// References held by the scheduler and the temporal managers at one
/// successful host checkpoint. A delay pins its own fact, not every record
/// committed since that fact.
#[derive(Default)]
pub(crate) struct Live {
    pub envelopes: BTreeSet<Id>,
    pub calls: BTreeSet<CallId>,
    pub reservations: BTreeSet<instance::Generation>,
    pub parents: BTreeMap<instance::Generation, instance::Generation>,
    pub delays: BTreeSet<Id>,
}

impl MemJournal {
    pub(super) fn released(&self) -> usize {
        self.checkpoint.as_ref().map_or(0, |c| c.released)
    }

    /// Absolute number of committed records, including released batches.
    #[must_use]
    pub fn committed_len(&self) -> usize {
        self.released() + self.records.len()
    }

    /// Contiguous suffix from an absolute checkpoint. A prefix with holes
    /// cannot be exported even if some of those older facts are still live.
    #[must_use]
    pub fn records_since(&self, position: usize) -> Option<&[Record]> {
        let start = position.checked_sub(self.released())?;
        if self
            .checkpoint
            .as_ref()
            .is_some_and(|c| c.released > 0 && start < c.pinned)
        {
            return None;
        }
        self.records.get(start..)
    }

    pub(super) fn command_view(
        &self,
    ) -> Result<instance_stop::InstanceCommandView, instance_stop::Error> {
        if let Some(checkpoint) = &self.checkpoint
            && let Some(base) = &checkpoint.commands
        {
            let mut view = base.clone();
            for record in &self.records[checkpoint.pinned..] {
                view.apply(record)?;
            }
            return Ok(view);
        }
        instance_stop::InstanceCommandView::from_records(&self.records)
    }

    pub(crate) fn release_history(
        &mut self,
        mut live: Live,
        loops: bool,
        stops: bool,
    ) -> Result<(), Error> {
        let mut commands = if stops {
            Some(self.instance_commands()?)
        } else {
            None
        };
        if let Some(view) = &mut commands {
            view.retain_live();
        }
        // Even before the first Loop opens its parent tree may have started.
        if loops && self.command_loops.is_none() {
            self.command_loops = Some(Box::new(self.loop_protocol()?));
        }
        if let Some(view) = self.command_loops.as_deref_mut() {
            view.retain_live();
        }
        self.sessions.retain(|_, session| {
            session.writes.retain(|_, settled| !*settled);
            session.phase != SessionPhase::Exited
        });
        self.inbound_calls.retain(|_, call| call.open);

        let committed = self.committed_len();
        let mut latest = BTreeMap::new();
        if !self.sessions.is_empty() {
            for record in &self.records {
                if let Record::Ingress(ingress) = record
                    && let Some(InboundExchangeRecord::Session(
                        SessionIngressRecord::Open(id) | SessionIngressRecord::Message(id),
                    )) = ingress.exchange.as_deref()
                    && self.sessions.contains_key(id)
                {
                    latest.insert(*id, ingress.envelope.meta().sys().id());
                }
            }
        }
        live.include_reservation_ancestors(self);
        self.records.retain(|record| match record {
            Record::Ingress(ingress) => {
                let id = ingress.envelope.meta().sys().id();
                live.envelopes.remove(&id)
                    || ingress
                        .routes
                        .iter()
                        .any(|route| live.reservations.contains(&route.target))
                    || match ingress.exchange.as_deref() {
                        Some(InboundExchangeRecord::Call(call)) => {
                            self.inbound_calls.contains_key(&call.reference)
                        }
                        Some(InboundExchangeRecord::Session(
                            SessionIngressRecord::Open(session)
                            | SessionIngressRecord::Message(session),
                        )) => latest.get(session) == Some(&id),
                        None => false,
                    }
            }
            Record::Transaction(tx) => live.retain_transaction(tx),
            Record::Egress(EgressRecord::Call(call)) => live.calls.contains(&call.intent.call_id),
            Record::Egress(EgressRecord::Session(session)) => self
                .sessions
                .get(&session.session_id)
                .is_some_and(|state| match &session.status {
                    SessionStatus::Opening(_) => true,
                    SessionStatus::WriteOpen(write) => state.writes.contains_key(&write.write_ref),
                    SessionStatus::Opened
                    | SessionStatus::WriteSettled(_)
                    | SessionStatus::WriteAbandoned(_) => false,
                }),
        });
        self.checkpoint = Some(Box::new(Checkpoint {
            released: committed - self.records.len(),
            pinned: self.records.len(),
            commands,
            parents: live.parents,
        }));
        Ok(())
    }
}

impl Live {
    /// A producer may already have stopped when its reserved descendant
    /// starts under a closing parent. Keep the exact old generation chain.
    fn include_reservation_ancestors(&mut self, journal: &MemJournal) {
        if self.reservations.is_empty() {
            return;
        }
        let mut sources = BTreeSet::new();
        for record in journal.records.iter().rev() {
            let Record::Transaction(tx) = record else {
                continue;
            };
            if tx
                .routes
                .iter()
                .any(|route| self.reservations.contains(&route.target))
            {
                sources.insert(tx.instance.clone());
            }
            if let Some(parent) = &tx.parent_instance
                && sources.remove(&tx.instance)
            {
                self.parents.insert(tx.instance.clone(), parent.clone());
                sources.insert(parent.clone());
            }
        }
        if let Some(previous) = &journal.checkpoint {
            for mut source in sources {
                while let Some(parent) = previous.parents.get(&source) {
                    self.parents.insert(source, parent.clone());
                    source = parent.clone();
                }
            }
        }
    }

    fn retain_transaction(&mut self, tx: &TransactionRecord) -> bool {
        // The same envelope can occur in many Again facts. As in
        // recorded_envelope, only its first occurrence is needed.
        let mut pinned = false;
        for envelope in tx
            .emissions
            .iter()
            .map(|e| &e.envelope)
            .chain(
                tx.loop_protocol()
                    .into_iter()
                    .flat_map(loop_protocol::LoopRecord::envelopes),
            )
            .chain(tx.retry_record.iter().flat_map(|packet| packet.envelopes()))
        {
            pinned |= self.envelopes.remove(&envelope.meta().sys().id());
        }
        pinned
            || tx
                .routes
                .iter()
                .any(|route| self.reservations.contains(&route.target))
            || tx.deadline_ids.iter().any(|(kind, id)| {
                *kind == DeadlineKind::RecurrenceDelay && self.delays.contains(id)
            })
    }
}
