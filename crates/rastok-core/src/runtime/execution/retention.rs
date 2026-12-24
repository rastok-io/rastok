//! Checkpoint roots are the outstanding obligations, not a time interval.
//! In particular an idle scheduler can still have a delayed recurrence.

use super::*;
use crate::journal::{MemJournal, retention::Live, retry_protocol};

impl crate::runtime::DeliveryRoutes {
    fn release_inactive(&mut self, live: &BTreeSet<envelope::EdgeIndex>) {
        for (index, slot) in self.entries.iter_mut().enumerate() {
            if let Some((path, _)) = slot
                && (path.starts_with("@loop:") || path.starts_with("@retry:"))
                && !live.contains(&envelope::EdgeIndex(index))
            {
                *slot = None;
            }
        }
    }
}

impl Execution<'_> {
    /// Release acknowledged historical facts from this execution's own
    /// volatile journal. The retained set supports continued execution, not
    /// reconstruction after a stop. A host that needs replay must export
    /// the complete batch before calling this method.
    ///
    /// # Errors
    /// An incompatible journal or invalid lifecycle or Loop prefix prevents
    /// the checkpoint.
    pub fn release_history(&mut self, journal: &mut MemJournal) -> Result<(), ExecutionFault> {
        self.preflight(journal)?;
        let mut live = Live::default();
        let mut routes = BTreeSet::new();
        for (reference, instance) in &self.instances {
            routes.extend(instance.residual.iter().map(|delivery| delivery.edge));
            if let Some(parent) = &instance.parent {
                live.parents.insert(reference.clone(), parent.clone());
            }
            if let instance::Phase::Closing { cause, .. }
            | instance::Phase::Stopping { cause, .. } = &instance.phase
            {
                live.pin(cause);
            }
            match self.plan.nodes[instance.owner.index()].instance.lifetime {
                instance::Lifetime::Idle(_) => live.pin(&instance.last_activity),
                instance::Lifetime::Age(_)
                | instance::Lifetime::Slot(_)
                | instance::Lifetime::Once => live.pin(&instance.created_by),
                instance::Lifetime::Persistent => {}
            }
        }
        for (reference, waiting) in &self.waiting {
            live.reservations.insert(reference.clone());
            live.pin(&waiting.created_by);
            live.pin(&waiting.last_activity);
        }
        for work in &self.lifecycle {
            live.pin(&work.cause);
            if work.lifecycle == node::Lifecycle::Start {
                live.reservations.insert(work.instance.clone());
            }
        }
        for command in self.instance_commands.iter().flatten() {
            live.envelopes.insert(command.cause);
        }
        for delivery in self
            .scheduler
            .mailboxes
            .queues
            .values()
            .flatten()
            .chain(self.graph_admission_deliveries())
            .chain(
                self.settled_sessions
                    .iter()
                    .flat_map(|s| &s.terminal_delivery),
            )
        {
            routes.insert(delivery.edge);
            live.pin(&delivery.envelope);
        }
        for (id, pending) in &self.pending {
            routes.insert(pending.delivery.edge);
            live.calls.insert(*id);
            live.pin(&pending.delivery.envelope);
        }
        for pending in self.inbound_calls.values() {
            live.pin(&pending.request);
            if let Some(response) = &pending.response {
                routes.insert(response.delivery.edge);
                live.pin(&response.delivery.envelope);
            }
        }
        for pending in self.sessions.values() {
            routes.extend(pending.opening_delivery.iter().map(|d| d.edge));
            live.pin(&pending.opening);
        }
        for pending in self.session_writes.values() {
            routes.insert(pending.delivery.edge);
            live.pin(&pending.delivery.envelope);
        }
        let paths = self.scheduler.mailboxes.routes();
        if let Some(fold) = &self.loop_manager {
            for (id, state) in fold.runs() {
                use crate::journal::loop_protocol::Phase;
                match state.phase {
                    Phase::Closed | Phase::Expired => continue,
                    Phase::AwaitingAdmission => {
                        live.delays.insert(state.admission);
                        live.envelopes.extend(state.reentry_cause);
                    }
                    Phase::Active => {}
                }
                routes.extend(paths.find(&loop_manager::manager_edge(*id, &state.entry)));
                live.pin(&state.state);
                if let Some(command) = &state.pending {
                    live.envelopes.insert(command.value.cause());
                }
            }
        }
        if let Some(fold) = &self.retry_manager {
            for (id, state) in fold.operations() {
                if state.phase != retry_protocol::Phase::Closed {
                    routes.extend(paths.find(&retry_protocol::admission_edge(*id, &state.entry)));
                    live.calls.extend(state.call);
                    live.pin(&state.envelope);
                    live.envelopes.extend(state.terminal_parent());
                }
            }
        }
        journal
            .release_history(live, self.has_loops, self.instance_commands.is_some())
            .map_err(ExecutionFault::Journal)?;
        if let Some(fold) = self.loop_manager.as_deref_mut() {
            fold.retain_live();
        }
        if let Some(fold) = self.retry_manager.as_deref_mut() {
            fold.retain_live(|reference| self.instances.contains_key(reference));
        }
        let mailboxes = &mut self.scheduler.mailboxes;
        if self.has_loops || self.retry_manager.is_some() {
            mailboxes.routes.release_inactive(&routes);
        }
        let active = |source: &instance::Generation| {
            self.instances.contains_key(source) || self.waiting.contains_key(source)
        };
        mailboxes.queues.retain(|_, queue| !queue.is_empty());
        mailboxes
            .edge_seq
            .retain(|(index, source), _| mailboxes.routes.get(*index).is_some() && active(source));
        if let Some(graph) = self.graph_loops.as_mut() {
            graph.sequences.retain(|(_, source), _| active(source));
        }
        // Expiry normally ignores stale entries. A long idle timeout or a
        // stream of short Calls must not turn them into a second history.
        // Retain the original (date, creation order) keys of live deadlines.
        let mut dated = core::mem::take(&mut self.scheduler.dated);
        dated.retain(|_, obligation| self.deadline_is_live(obligation));
        self.scheduler.dated = dated;
        Ok(())
    }

    fn deadline_is_live(&self, obligation: &Obligation) -> bool {
        let mailboxes = &self.scheduler.mailboxes;
        match obligation {
            Obligation::InboundCallBudget { call_id, .. } => {
                self.inbound_calls.contains_key(call_id)
            }
            Obligation::DeliveryBudget {
                connector,
                edge,
                delivery,
                instance,
            } => {
                mailboxes
                    .find_by_ref(self.slot_of(connector), instance, edge, *delivery)
                    .is_some()
                    || self.pending.values().any(|call| {
                        &call.instance == instance
                            && call.delivery.envelope.meta().sys().id() == *delivery
                            && mailboxes.routes.text(call.delivery.edge) == edge
                    })
                    || self.sessions.values().any(|session| {
                        !session.opened
                            && &session.instance == instance
                            && session.opening.meta().sys().id() == *delivery
                    })
            }
            Obligation::JoinWithin {
                operator,
                edge,
                delivery,
                instance,
            } => mailboxes
                .find_by_ref(self.slot_of(operator), instance, edge, *delivery)
                .is_some(),
            Obligation::LoopDelay { run, state, .. } => self
                .loop_manager
                .as_ref()
                .and_then(|fold| fold.run(*run))
                .is_some_and(|s| s.admission == *state),
            Obligation::RetryDelay { attempt, .. } => self
                .retry_manager
                .as_ref()
                .and_then(|fold| fold.operation(attempt.operation))
                .is_some_and(|s| s.ordinal == attempt.ordinal),
            Obligation::InstanceClosing { instance, .. } => self.closing.contains(instance),
            Obligation::InstanceLifetime {
                instance,
                cause,
                deadline,
                ..
            } => {
                let activity = if let Some(waiting) = self.waiting.get(instance) {
                    &waiting.last_activity
                } else if let Some(active) = self.instances.get(instance)
                    && matches!(active.phase, instance::Phase::Open)
                {
                    &active.last_activity
                } else {
                    return false;
                };
                *deadline != InstanceDeadline::Idle || activity.meta().sys().id() == *cause
            }
        }
    }
}

impl Live {
    fn pin(&mut self, envelope: &Envelope) {
        self.envelopes.insert(envelope.meta().sys().id());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retired_manager_edges_leave_no_paths_and_do_not_renumber_live_deliveries() {
        let mut routes = crate::runtime::DeliveryRoutes::default();
        let port = node::Port::new("in").unwrap();
        let spatial = routes.insert("app.in".into(), port.clone());
        let first = routes.insert("@retry:first:in".into(), port.clone());
        let pending = routes.insert("@loop:pending:in".into(), port.clone());
        for n in 0..256 {
            routes.insert(alloc::format!("@retry:{n}:in"), port.clone());
            routes.release_inactive(&BTreeSet::from([pending]));
            assert!(routes.entries.len() <= 4);
            assert_eq!(routes.get(pending), Some(("@loop:pending:in", &port)));
            assert_eq!(routes.get(spatial), Some(("app.in", &port)));
            assert_eq!(routes.find("@retry:first:in"), None);
            assert_eq!(routes.get(first), None);
        }
    }
}
