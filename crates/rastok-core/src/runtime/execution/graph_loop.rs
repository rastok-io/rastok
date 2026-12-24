//! The Graph-hosted half of the Loop manager. The specification defines one
//! manager model for all hosts (loop.md §2); the code splits it by host. A
//! Graph has no handler, application mailbox or mutable application state.
//! This file retains its opening admission at the boundary, deploys entry
//! routes into contained Executors, propagates run contexts, collects
//! verdicts from child transactions, and checks their causal quiescence.
//! Shared protocol, command, fuel and closing handling is in `loop_manager`.
//!
//! Retained Loop Graph admissions stop boundary expansion before fan-out.
//! The attached manager owns these bounded deliveries; Graphs stay scopes.

use super::*;
use crate::envelope;
use crate::instance;
use crate::journal::loop_protocol::{self as protocol, Fact, LoopRecord, OpeningAdmissionId};
use crate::node;
use crate::plan::{Destination, Endpoint, LoopCommandTarget, RouteSelection};

#[derive(Debug, Clone)]
pub(super) struct BoundaryRoute {
    pub source: Endpoint,
    pub destination: Endpoint,
}

#[derive(Debug, Clone)]
struct Admission {
    owner: node::NodeIndex,
    instance: instance::Generation,
    opening: OpeningAdmissionId,
    delivery: envelope::Delivery,
}

#[derive(Debug, Default)]
pub(super) struct GraphLoops {
    admissions: BTreeMap<Id, Admission>,
    // The key matches Mailboxes::edge_seq: (EdgeIndex, Generation). Each
    // delivery is sequenced here or in a mailbox, never in both. These
    // admissions belong to the manager; merging the queues would give the
    // Graph the application mailbox that loop.md §2 forbids.
    pub(super) sequences: BTreeMap<(envelope::EdgeIndex, instance::Generation), u64>,
    contexts: BTreeMap<Id, Vec<LoopRunId>>,
}

struct Selection {
    destinations: BTreeSet<Endpoint>,
    commands: Vec<LoopCommandTarget>,
    terminals: BTreeSet<node::NodeIndex>,
    instance_stops: Vec<crate::plan::InstanceStopTarget>,
}

impl Execution<'_> {
    pub(super) fn graph_admission_deliveries(&self) -> impl Iterator<Item = &envelope::Delivery> {
        self.graph_loops
            .iter()
            .flat_map(|graph| graph.admissions.values().map(|a| &a.delivery))
    }

    fn graph_entry(&self, endpoint: &Endpoint) -> Option<node::NodeIndex> {
        let owner = &self.plan.nodes[endpoint.node.index()];
        (owner.kind() == node::Kind::Graph
            && owner
                .loop_spec()
                .is_some_and(|spec| spec.entry == endpoint.port))
        .then_some(endpoint.node)
    }

    fn select_graph_routes(
        &self,
        source: &Endpoint,
        envelope: &Envelope,
    ) -> Result<Selection, ExecutionFault> {
        let mut selected = Selection {
            destinations: BTreeSet::new(),
            commands: Vec::new(),
            terminals: BTreeSet::new(),
            instance_stops: Vec::new(),
        };
        let mut pending = vec![source.clone()];
        let mut visited = BTreeSet::new();
        let mut value = None;
        while let Some(endpoint) = pending.pop() {
            if !visited.insert(endpoint.clone()) {
                return Err(graph_error(
                    &node::OwnerPath::root(),
                    "a selected boundary route repeats a crossing",
                ));
            }
            for rule in self
                .plan
                .reference_routes()
                .filter(|rule| rule.source == endpoint)
            {
                let destinations = match &rule.selection {
                    RouteSelection::All(destinations) => destinations.as_slice(),
                    RouteSelection::Cases(_) => {
                        let current = match value.as_ref() {
                            Some(current) => current,
                            None => value.insert(
                                DataSlot::at_port(envelope, None)
                                    .materialize()
                                    .map_err(ExecutionFault::Fault)?,
                            ),
                        };
                        rule.selection.selected(current).ok_or_else(|| {
                            graph_error(&node::OwnerPath::root(), "a produced case has no route")
                        })?
                    }
                };
                // This path order determines passive-Graph traversal and the
                // discovery order of commands and instance stops. The BTreeSet
                // deduplicates endpoints; prepare_graph_routes restores their
                // canonical delivery order with endpoint_order.
                let mut destinations: Vec<_> = destinations.iter().collect();
                crate::sort::by(&mut destinations, |left, right| {
                    destination_order(self.plan, left, right)
                });
                for destination in destinations {
                    match destination {
                        Destination::InstanceStop(target) => {
                            selected.instance_stops.push(target.clone())
                        }
                        Destination::Discard => {}
                        Destination::LoopCommand(command) => {
                            selected.commands.push(command.clone())
                        }
                        Destination::Port(target) => {
                            let owner = target.node;
                            if self.plan.nodes[owner.index()].kind() == node::Kind::Graph {
                                if self.graph_entry(target).is_some() {
                                    if !selected.destinations.insert(target.clone()) {
                                        return Err(graph_error(
                                            &self.plan.nodes[owner.index()].path,
                                            "a Graph admission was selected twice",
                                        ));
                                    }
                                    continue;
                                }
                                if self.plan.nodes[owner.index()]
                                    .loop_spec()
                                    .is_some_and(|spec| spec.terminals.contains(&target.port))
                                {
                                    selected.terminals.insert(owner);
                                }
                                if !self.plan.nodes[owner.index()].path.is_root() {
                                    pending.push(target.clone());
                                    continue;
                                }
                            }
                            if !selected.destinations.insert(target.clone()) {
                                return Err(graph_error(
                                    &self.plan.nodes[owner.index()].path,
                                    "a selected route repeats its destination",
                                ));
                            }
                        }
                    }
                }
            }
        }
        Ok(selected)
    }

    pub(super) fn graph_instance_stop_targets(
        &self,
        source: &Endpoint,
        envelope: &Envelope,
    ) -> Result<Vec<crate::plan::InstanceStopTarget>, ExecutionFault> {
        Ok(self.select_graph_routes(source, envelope)?.instance_stops)
    }

    pub(super) fn prepare_graph_routes(
        &self,
        journal: &dyn InstanceAdmissions,
        source: &Endpoint,
        source_instance: Option<&instance::Generation>,
        envelope: &Envelope,
        candidates: &mut BTreeMap<instance::Generation, InstanceCandidate>,
        expand_entry: bool,
    ) -> Result<Vec<PreparedEdge>, ExecutionFault> {
        let destinations =
            if !expand_entry && source_instance.is_none() && self.graph_entry(source).is_some() {
                BTreeSet::from([source.clone()])
            } else {
                self.select_graph_routes(source, envelope)?.destinations
            };
        let mut destinations: Vec<_> = destinations.into_iter().collect();
        crate::sort::by(&mut destinations, |left, right| {
            endpoint_order(self.plan, left).cmp(&endpoint_order(self.plan, right))
        });
        let mut prepared = Vec::new();
        let source_owner = source.node;
        for destination in destinations {
            let target_owner = destination.node;
            let source_chain = self.scope_chain(source_owner)?;
            let target_chain = self.scope_chain(target_owner)?;
            let scope = source_chain
                .iter()
                .zip(target_chain)
                .take_while(|(left, right)| left == right)
                .map(|(owner, _)| *owner)
                .last()
                .ok_or_else(|| {
                    graph_error(&node::OwnerPath::root(), "a route has no common scope")
                })?;
            let from = source.clone();
            let to = destination.clone();
            let reading = self.port_reading(&from, &to, envelope);
            let envelope = reading.as_deref().unwrap_or(envelope);
            let data = DataSlot {
                ty: match self.plan.nodes[destination.node.index()].kind() {
                    node::Kind::Operator | node::Kind::Connector => {
                        self.plan.resolved_ports().endpoint_type(&to)
                    }
                    node::Kind::Graph => self
                        .plan
                        .graph_ports(target_owner)
                        .and_then(|ports| ports.iter().find(|port| port.port == destination.port))
                        .and_then(|port| port.ty.as_ref()),
                },
                ..DataSlot::at_port(envelope, None)
            };
            let target = if self.plan.nodes[to.node.index()].kind() != node::Kind::Graph
                || self.graph_entry(&destination).is_some()
            {
                Some(self.prepare_owner_target(
                    journal,
                    scope,
                    source_instance,
                    target_owner,
                    envelope,
                    &data,
                    candidates,
                )?)
            } else {
                None
            };
            prepared.push(PreparedEdge {
                edge: Edge {
                    owner: scope,
                    from,
                    to: Some(to),
                },
                target,
                reading,
                boundary: Some(Box::new(BoundaryRoute {
                    source: source.clone(),
                    destination,
                })),
            });
        }
        Ok(prepared)
    }

    pub(super) fn prepared_edge_text(&self, prepared: &PreparedEdge) -> String {
        let Some(boundary) = &prepared.boundary else {
            return self.edge_text(&prepared.edge);
        };
        if boundary.source == boundary.destination {
            // Public ingress is already a fact, not a spatial self-edge.
            return format!("@ingress:{}", boundary.source.port);
        }
        format!(
            "{}>{}",
            endpoint_text(self.plan, &boundary.source),
            endpoint_text(self.plan, &boundary.destination)
        )
    }

    pub(super) fn prepared_graph_entry(&self, prepared: &PreparedEdge) -> Option<node::NodeIndex> {
        prepared
            .boundary
            .as_ref()
            .and_then(|boundary| self.graph_entry(&boundary.destination))
    }

    pub(super) fn deliver_graph_admission(
        &mut self,
        route: &PreparedEdge,
        candidates: &BTreeMap<instance::Generation, InstanceCandidate>,
        envelope: &Envelope,
        source: Option<&instance::Generation>,
    ) -> bool {
        let Some(owner) = self.prepared_graph_entry(route) else {
            return false;
        };
        let Some(target) = &route.target else {
            return false;
        };
        let Some(to) = route.edge.to.as_ref() else {
            return false;
        };
        let edge = self.prepared_edge_text(route);
        let source = source.unwrap_or(&target.scope).clone();
        let reference = ids::delivery_id(&edge, envelope.meta().sys().id());
        let opening = if self.plan.nodes[owner.index()].path.is_root() {
            OpeningAdmissionId::Ingress {
                inbound: envelope.meta().sys().id(),
                port: to.port.clone(),
            }
        } else {
            OpeningAdmissionId::Delivery(reference)
        };
        let Some(graph) = self.graph_loops.as_deref_mut() else {
            return false;
        };
        let edge = self
            .scheduler
            .mailboxes
            .routes
            .insert(edge, to.port.clone());
        let seq = graph.sequences.entry((edge, source.clone())).or_default();
        *seq += 1;
        graph.admissions.insert(
            reference,
            Admission {
                owner,
                instance: target.reference.clone(),
                opening,
                delivery: envelope::Delivery {
                    edge,
                    seq: *seq,
                    source_instance: source,
                    envelope: envelope.clone(),
                },
            },
        );
        self.apply_instance_admissions(target, candidates, envelope);
        true
    }

    pub(super) fn graph_admission_load(&self) -> usize {
        self.graph_loops.as_deref().map_or(0, |graph| {
            graph
                .admissions
                .values()
                .filter(|admission| {
                    self.loop_manager.as_deref().is_none_or(|fold| {
                        fold.run(protocol::run_ref(&admission.instance, &admission.opening))
                            .is_none()
                    })
                })
                .count()
        })
    }

    pub(super) fn graph_context(&self, delivery: &envelope::Delivery) -> &[LoopRunId] {
        self.graph_context_for(ids::delivery_id(
            self.scheduler.mailboxes.routes.text(delivery.edge),
            delivery.envelope.meta().sys().id(),
        ))
    }

    pub(super) fn graph_context_for(&self, delivery: Id) -> &[LoopRunId] {
        self.graph_loops
            .as_deref()
            .and_then(|graph| graph.contexts.get(&delivery))
            .map_or(&[], Vec::as_slice)
    }

    pub(super) fn graph_run_has_work(&self, run: LoopRunId) -> bool {
        // Deadline coverage (loop.md §7) relies on plan::graph_loop refusing
        // joins with a guard, within or last and requiring a positive constant
        // timeout for every outbound Call. Queued deliveries, pending Calls,
        // open Retry operations and nested runs below represent the remaining
        // deadline obligations; no separate deadline scan is needed.
        if self.graph_loops.is_none() {
            return false;
        }
        self.scheduler
            .mailboxes
            .queues
            .values()
            .flatten()
            .chain(self.pending.values().map(|pending| &pending.delivery))
            .any(|delivery| self.graph_context(delivery).contains(&run))
            || self.retry_manager.as_deref().is_some_and(|fold| {
                fold.operations().any(|(_, state)| {
                    state.phase != crate::journal::retry_protocol::Phase::Closed
                        && self.graph_context_for(state.opening).contains(&run)
                })
            })
            || self.graph_loops.as_deref().is_some_and(|graph| {
                graph
                    .admissions
                    .values()
                    .any(|admission| self.graph_context(&admission.delivery).contains(&run))
            })
            || self.loop_manager.as_deref().is_some_and(|fold| {
                fold.runs().any(|(_, state)| {
                    matches!(
                        state.phase,
                        protocol::Phase::Active | protocol::Phase::AwaitingAdmission
                    ) && state.enclosing.contains(&run)
                })
            })
    }

    pub(super) fn graph_run_awaits_verdict(&self, run: LoopRunId, state: &protocol::Run) -> bool {
        state.phase == protocol::Phase::Active
            && state.pending.is_none()
            && self.instances.get(&state.instance).is_some_and(|instance| {
                matches!(instance.phase, instance::Phase::Open)
                    && self.plan.nodes[instance.owner.index()].kind() == node::Kind::Graph
            })
            && !self.graph_run_has_work(run)
    }

    pub(super) fn graph_stop_cursors(
        &self,
        instance: &instance::Generation,
    ) -> Vec<crate::journal::ConsumedPosition> {
        self.graph_loops
            .as_deref()
            .into_iter()
            .flat_map(|graph| graph.admissions.values())
            .filter(|admission| admission.instance == *instance)
            .map(|admission| crate::journal::ConsumedPosition {
                edge: self
                    .scheduler
                    .mailboxes
                    .routes
                    .text(admission.delivery.edge)
                    .to_string(),
                source: admission.delivery.source_instance.clone(),
                seq: admission.delivery.seq,
            })
            .collect()
    }

    pub(super) fn discard_graph_admissions(&mut self, instance: &instance::Generation) {
        if let Some(graph) = self.graph_loops.as_deref_mut() {
            graph.admissions.retain(|reference, admission| {
                if admission.instance == *instance {
                    graph.contexts.remove(reference);
                    false
                } else {
                    true
                }
            });
        }
    }

    pub(super) fn open_graph_loop(
        &mut self,
        journal: &mut dyn Journal,
    ) -> Result<bool, ExecutionFault> {
        let next = self.next_graph_admission().cloned();
        let Some(admission) = next else {
            return Ok(false);
        };
        let spec = self.plan.nodes[admission.owner.index()]
            .loop_spec()
            .ok_or_else(|| {
                graph_error(
                    admission.instance.address().owner(),
                    "a Graph admission lost its Loop specification",
                )
            })?;
        let fuel = match spec.fuel.as_ref().map(|fuel| &fuel.resolved) {
            Some(crate::value::Value::Int(value)) if *value > 0 => *value as u64,
            Some(crate::value::Value::Uint(value)) if *value > 0 => *value,
            None if spec.proof.is_some() => super::loop_manager::entry_measure_budget(
                spec.proof.as_ref().ok_or_else(|| {
                    graph_error(
                        admission.instance.address().owner(),
                        "a Loop admission lost its measure",
                    )
                })?,
                &admission.delivery.envelope,
                &admission.instance,
            )?,
            _ => {
                return Err(graph_error(
                    admission.instance.address().owner(),
                    "Graph Loop requires a positive retained fuel bound",
                ));
            }
        };
        let record = super::loop_manager::manager_record(
            &admission.instance,
            admission.delivery.envelope.meta().sys().id(),
            LoopRecord {
                context: self.graph_context(&admission.delivery).to_vec(),
                facts: vec![Fact::Opened {
                    run: protocol::run_ref(&admission.instance, &admission.opening),
                    instance: admission.instance.clone(),
                    opening: admission.opening,
                    entry: self
                        .scheduler
                        .mailboxes
                        .routes
                        .port(admission.delivery.edge)
                        .clone(),
                    fuel,
                    state: admission.delivery.envelope,
                }],
                ..LoopRecord::default()
            },
        );
        journal.commit(record).map_err(ExecutionFault::Journal)?;
        self.refresh_loop_manager(journal)?;
        Ok(true)
    }

    pub(super) fn graph_admission_ready(&self) -> bool {
        self.next_graph_admission().is_some()
    }

    pub(super) fn graph_admission_is_head(&self, run: LoopRunId) -> bool {
        let Some(graph) = self.graph_loops.as_deref() else {
            return true;
        };
        let Some(admission) = graph
            .admissions
            .values()
            .find(|admission| protocol::run_ref(&admission.instance, &admission.opening) == run)
        else {
            return true;
        };
        !graph.admissions.values().any(|earlier| {
            earlier.instance == admission.instance
                && earlier.delivery.edge == admission.delivery.edge
                && earlier.delivery.source_instance == admission.delivery.source_instance
                && earlier.delivery.seq < admission.delivery.seq
        })
    }

    fn next_graph_admission(&self) -> Option<&Admission> {
        self.graph_loops.as_deref().and_then(|graph| {
            let unopened = |admission: &Admission| {
                self.loop_manager.as_deref().is_none_or(|fold| {
                    fold.run(protocol::run_ref(&admission.instance, &admission.opening))
                        .is_none()
                })
            };
            graph.admissions.values().find(|admission| {
                self.instances
                    .get(&admission.instance)
                    .is_some_and(|instance| matches!(instance.phase, instance::Phase::Open))
                    && unopened(admission)
                    // Open in the input's FIFO order, even when several runs
                    // are opened before their first admission. Derived ids
                    // identify the runs; they cannot reorder this stream.
                    && !graph.admissions.values().any(|earlier| {
                        earlier.instance == admission.instance
                            && earlier.delivery.edge == admission.delivery.edge
                            && earlier.delivery.source_instance
                                == admission.delivery.source_instance
                            && earlier.delivery.seq < admission.delivery.seq
                            && unopened(earlier)
                    })
            })
        })
    }

    pub(super) fn admit_graph_loop(
        &mut self,
        journal: &mut dyn Journal,
        owner: node::NodeIndex,
        run: LoopRunId,
        current: &protocol::Run,
        envelope: Envelope,
    ) -> Result<bool, ExecutionFault> {
        let source = Endpoint {
            node: owner,
            port: current.entry.clone(),
        };
        let mut candidates = BTreeMap::new();
        let routes = self.prepare_graph_routes(
            &&*journal,
            &source,
            Some(&current.instance),
            &envelope,
            &mut candidates,
            true,
        )?;
        match self.check_room_for_routes(core::iter::once(routes.as_slice())) {
            Err(
                ExecutionFault::MailboxFull { .. } | ExecutionFault::RecurrenceQueueFull { .. },
            ) => {
                return Ok(false);
            }
            result => result?,
        }
        let mut record = super::loop_manager::manager_record(
            &current.instance,
            envelope.meta().sys().id(),
            LoopRecord {
                context: current.enclosing.clone(),
                facts: vec![Fact::Admitted {
                    run,
                    iteration: current.iteration,
                    admission: current.admission,
                    envelope: envelope.clone(),
                }],
                ..LoopRecord::default()
            },
        );
        let opening = if current.iteration == 0 {
            let admission = self
                .graph_loops
                .as_deref()
                .and_then(|graph| {
                    graph.admissions.iter().find(|(_, admission)| {
                        protocol::run_ref(&admission.instance, &admission.opening) == run
                    })
                })
                .ok_or_else(|| {
                    graph_error(
                        current.instance.address().owner(),
                        "a Graph opening lost its retained admission",
                    )
                })?;
            record.consumed.push(crate::journal::ConsumedPosition {
                edge: self
                    .scheduler
                    .mailboxes
                    .routes
                    .text(admission.1.delivery.edge)
                    .to_string(),
                source: admission.1.delivery.source_instance.clone(),
                seq: admission.1.delivery.seq,
            });
            Some(*admission.0)
        } else {
            None
        };
        record.routes = routes
            .iter()
            .filter_map(|route| {
                route.target.as_ref().map(|target| RoutedDelivery {
                    delivery: envelope.meta().sys().id(),
                    edge: self.prepared_edge_text(route),
                    target: target.reference.clone(),
                })
            })
            .collect();
        let context: Vec<_> = current
            .enclosing
            .iter()
            .copied()
            .chain(core::iter::once(run))
            .collect();
        let contexts = self.graph_route_contexts(&context, &routes, envelope.meta().sys().id());
        if let Some(packet) = record.loop_record.as_deref_mut() {
            packet.routes = contexts.clone();
            crate::sort::by_key(&mut packet.routes, |route| route.delivery);
        }
        self.retain_deadlines(
            &mut record,
            self.route_deadlines(&routes, &candidates, &envelope),
        )?;
        journal.commit(record).map_err(ExecutionFault::Journal)?;
        if let Some(graph) = self.graph_loops.as_deref_mut() {
            if let Some(opening) = opening {
                graph.admissions.remove(&opening);
                graph.contexts.remove(&opening);
            }
            graph.contexts.extend(
                contexts
                    .into_iter()
                    .map(|route| (route.delivery, route.runs)),
            );
        }
        self.route_prepared(routes, &candidates, &envelope, Some(&current.instance));
        self.refresh_loop_manager(journal)?;
        Ok(true)
    }

    pub(super) fn graph_emission_contexts(
        &self,
        record: &crate::journal::TransactionRecord,
        routes: &[Vec<PreparedEdge>],
    ) -> Vec<protocol::RoutedContext> {
        let Some(packet) = record.loop_protocol() else {
            return Vec::new();
        };
        let mut contexts = Vec::new();
        for (emission, routes) in record.emissions.iter().zip(routes) {
            contexts.extend(self.graph_route_contexts(
                &packet.context,
                routes,
                emission.envelope.meta().sys().id(),
            ));
        }
        crate::sort::by_key(&mut contexts, |route| route.delivery);
        contexts
    }

    fn graph_route_contexts(
        &self,
        context: &[LoopRunId],
        routes: &[PreparedEdge],
        envelope: Id,
    ) -> Vec<protocol::RoutedContext> {
        let mut contexts = Vec::new();
        for route in routes {
            let Some(target) = &route.target else {
                continue;
            };
            let runs: Vec<_> = context
                .iter()
                .copied()
                .filter(|run| {
                    self.loop_manager
                        .as_deref()
                        .and_then(|fold| fold.run(*run))
                        .is_some_and(|state| target.chain.contains(&state.instance))
                })
                .collect();
            if !runs.is_empty() {
                contexts.push(protocol::RoutedContext {
                    delivery: ids::delivery_id(&self.prepared_edge_text(route), envelope),
                    runs,
                });
            }
        }
        crate::sort::by_key(&mut contexts, |route| route.delivery);
        contexts
    }

    pub(super) fn retain_graph_verdicts(
        &self,
        record: &mut crate::journal::TransactionRecord,
    ) -> Result<(), ExecutionFault> {
        if self.graph_loops.is_none() {
            return Ok(());
        }
        let context = record
            .loop_protocol()
            .map_or(&[][..], |packet| packet.context.as_slice())
            .to_vec();
        let producer = self
            .plan
            .nodes
            .iter()
            .position(|owner| owner.path == record.owner_path)
            .map(|index| node::NodeIndex::new(index as u32))
            .ok_or_else(|| graph_error(&record.owner_path, "a producer has no declared owner"))?;
        let produced = self.graph_verdicts(
            &context,
            record.emissions.iter().map(|emission| {
                (
                    Endpoint {
                        node: producer,
                        port: emission.port.clone(),
                    },
                    &emission.envelope,
                )
            }),
        )?;
        if !produced.is_empty() {
            let Some(packet) = record.loop_record.as_deref_mut() else {
                return Err(graph_error(
                    &record.owner_path,
                    "a Graph verdict lost its application context",
                ));
            };
            packet.produced.extend(produced);
        }
        Ok(())
    }

    fn graph_verdicts<'e>(
        &self,
        context: &[LoopRunId],
        sources: impl IntoIterator<Item = (Endpoint, &'e Envelope)>,
    ) -> Result<Vec<protocol::CommandProduced>, ExecutionFault> {
        let mut produced = Vec::new();
        let mut terminals = BTreeMap::new();
        for (source, envelope) in sources {
            let selected = self.select_graph_routes(&source, envelope)?;
            for command in selected.commands {
                let target = &self.plan.nodes[command.owner.index()];
                if target.kind() != node::Kind::Graph {
                    continue;
                }
                let owner = &target.path;
                let (run, state) = context
                    .iter()
                    .find_map(|run| {
                        self.loop_manager
                            .as_deref()
                            .and_then(|fold| fold.run(*run))
                            .filter(|state| state.instance.address().owner() == owner)
                            .map(|state| (*run, state))
                    })
                    .ok_or_else(|| {
                        graph_error(
                            owner,
                            "a manager command has no exact consumed Loop context",
                        )
                    })?;
                let value = match command.kind {
                    crate::plan::LoopCommandKind::Next => {
                        protocol::CommandValue::Next(envelope.clone())
                    }
                    crate::plan::LoopCommandKind::Again => {
                        protocol::CommandValue::Again(envelope.meta().sys().id())
                    }
                    crate::plan::LoopCommandKind::Done => protocol::CommandValue::Done {
                        cause: envelope.meta().sys().id(),
                        kind: protocol::DoneKind::Explicit,
                    },
                };
                produced.push(protocol::CommandProduced::new(run, state.iteration, value));
            }
            for owner in selected.terminals {
                terminals.entry(owner).or_insert(envelope.meta().sys().id());
            }
        }
        for (owner, cause) in terminals {
            let path = &self.plan.nodes[owner.index()].path;
            let (run, state) = context
                .iter()
                .find_map(|run| {
                    self.loop_manager
                        .as_deref()
                        .and_then(|fold| fold.run(*run))
                        .filter(|state| state.instance.address().owner() == path)
                        .map(|state| (*run, state))
                })
                .ok_or_else(|| {
                    graph_error(
                        path,
                        "a terminal boundary crossing has no exact Loop context",
                    )
                })?;
            produced.push(protocol::CommandProduced::new(
                run,
                state.iteration,
                protocol::CommandValue::Done {
                    cause,
                    kind: protocol::DoneKind::Natural,
                },
            ));
        }
        Ok(produced)
    }

    pub(super) fn graph_entry_verdict(
        &self,
        run: LoopRunId,
        current: &protocol::Run,
    ) -> Result<Option<crate::journal::TransactionRecord>, ExecutionFault> {
        if current.phase != protocol::Phase::Active
            || current.pending.is_some()
            || !self
                .instances
                .get(&current.instance)
                .is_some_and(|instance| matches!(instance.phase, instance::Phase::Open))
            || !self.plan.nodes.iter().any(|owner| {
                owner.path == *current.instance.address().owner()
                    && owner.kind() == node::Kind::Graph
            })
        {
            return Ok(None);
        }
        let context: Vec<_> = current
            .enclosing
            .iter()
            .copied()
            .chain(core::iter::once(run))
            .collect();
        let produced = self.graph_verdicts(
            &context,
            core::iter::once((
                Endpoint {
                    node: node::NodeIndex::new(
                        self.plan
                            .nodes
                            .iter()
                            .position(|owner| owner.path == *current.instance.address().owner())
                            .ok_or_else(|| {
                                graph_error(
                                    current.instance.address().owner(),
                                    "a run has no declared owner",
                                )
                            })? as u32,
                    ),
                    port: current.entry.clone(),
                },
                &current.state,
            )),
        )?;
        if produced.is_empty() {
            return Ok(None);
        }
        Ok(Some(super::loop_manager::manager_record(
            &current.instance,
            current.state.meta().sys().id(),
            LoopRecord {
                context,
                produced,
                ..LoopRecord::default()
            },
        )))
    }

    /// Remove contexts with no live delivery or open Retry operation, then
    /// add the contexts recorded by the committed routes.
    pub(super) fn update_graph_loop_contexts(&mut self, contexts: Vec<protocol::RoutedContext>) {
        if self.graph_loops.is_none() {
            return;
        }
        let mut live: BTreeSet<_> = self
            .scheduler
            .mailboxes
            .queues
            .values()
            .flatten()
            .chain(self.pending.values().map(|pending| &pending.delivery))
            .map(|delivery| {
                ids::delivery_id(
                    self.scheduler.mailboxes.routes.text(delivery.edge),
                    delivery.envelope.meta().sys().id(),
                )
            })
            .collect();
        // Consuming an attempt releases its mailbox delivery, not the enclosing
        // Loop obligation. Keep the opening context until the operation closes.
        if let Some(fold) = self.retry_manager.as_deref() {
            live.extend(fold.operations().filter_map(|(_, state)| {
                (state.phase != crate::journal::retry_protocol::Phase::Closed)
                    .then_some(state.opening)
            }));
        }
        if let Some(graph) = self.graph_loops.as_deref_mut() {
            graph.contexts.retain(|reference, _| {
                live.contains(reference) || graph.admissions.contains_key(reference)
            });
            graph.contexts.extend(
                contexts
                    .into_iter()
                    .map(|route| (route.delivery, route.runs)),
            );
        }
    }

    pub(super) fn prepare_graph_emissions<'a>(
        &self,
        journal: &dyn InstanceAdmissions,
        owner: node::NodeIndex,
        instance: &instance::Generation,
        record: &'a crate::journal::TransactionRecord,
    ) -> Result<PreparedEmissions<'a>, ExecutionFault> {
        let mut candidates = BTreeMap::new();
        let mut routes = Vec::with_capacity(record.emissions.len());
        let mut commands = Vec::new();
        for emission in &record.emissions {
            let source = Endpoint {
                node: owner,
                port: emission.port.clone(),
            };
            commands.extend(self.prepare_instance_commands(
                journal,
                &source,
                Some(instance),
                &emission.envelope,
            )?);
            routes.push(self.prepare_graph_routes(
                journal,
                &source,
                Some(instance),
                &emission.envelope,
                &mut candidates,
                true,
            )?);
        }
        self.check_room_for_routes(routes.iter().map(Vec::as_slice))?;
        crate::sort::by_key(&mut commands, |command| command.id);
        self.check_instance_command_room(journal, &commands)?;
        Ok(PreparedEmissions {
            commands,
            contexts: self.graph_emission_contexts(record, &routes),
            emissions: Cow::Borrowed(&record.emissions),
            routes,
            candidates,
        })
    }

    pub(super) fn route_graph_emissions(
        &mut self,
        owner: node::NodeIndex,
        instance: &instance::Generation,
        prepared: PreparedEmissions<'_>,
    ) {
        self.enqueue_instance_commands(prepared.commands);
        for (emission, routes) in prepared.emissions.iter().zip(prepared.routes) {
            if self.plan.nodes[owner.index()].path.is_root() {
                self.outputs.push(BoundaryOutput {
                    port: emission.port.clone(),
                    envelope: emission.envelope.clone(),
                });
            }
            if let Some(views) = &mut self.observed {
                views.push(EnvelopeView {
                    node: (!self.plan.nodes[owner.index()].path.is_root())
                        .then(|| self.plan.nodes[owner.index()].path.clone()),
                    port: emission.port.clone(),
                    envelope: emission.envelope.clone(),
                });
            }
            self.route_prepared(
                routes,
                &prepared.candidates,
                &emission.envelope,
                Some(instance),
            );
        }
        self.update_graph_loop_contexts(prepared.contexts);
    }

    pub(super) fn restore_graph_manager(
        &mut self,
        journal: &dyn Journal,
        admissions: &dyn InstanceAdmissions,
        index: usize,
        owner: node::NodeIndex,
        record: &crate::journal::TransactionRecord,
        resume_at: LogicalTime,
    ) -> Result<(), ExecutionFault> {
        let invalid = |reason| ExecutionFault::InvalidRecovery {
            record: index,
            reason,
        };
        let packet = record
            .loop_protocol()
            .ok_or_else(|| invalid("a Graph manager record has no retained protocol"))?;
        if packet.facts.is_empty() {
            let run = packet
                .context
                .last()
                .ok_or_else(|| invalid("an entry verdict has no application context"))?;
            let state = self
                .loop_manager
                .as_deref()
                .and_then(|fold| fold.run(*run))
                .ok_or_else(|| invalid("an entry verdict has no admitted run"))?;
            if self.graph_entry_verdict(*run, state)?.as_ref() != Some(record) {
                return Err(invalid(
                    "a Graph entry verdict differs from its admitted source routes",
                ));
            }
            return Ok(());
        }
        if record.trigger != node::Trigger::Lifecycle(node::Lifecycle::Loop)
            || record.parent_instance.is_some()
            || record.close_scope.is_some()
            || !record.state_delta.is_empty()
            || !record.join_inputs.is_empty()
            || packet.facts.len() != 1
        {
            return Err(invalid(
                "a Graph manager record carries application work or competing transitions",
            ));
        }
        let mut derived = record.clone();
        if let Some(packet) = derived.loop_record.as_deref_mut() {
            packet.produced.clear();
        }
        self.retain_graph_verdicts(&mut derived)?;
        if derived.loop_protocol().map(|packet| &packet.produced) != Some(&packet.produced) {
            return Err(invalid("a manager emission changed its enclosing verdicts"));
        }
        match &packet.facts[0] {
            Fact::Opened {
                run,
                instance,
                opening,
                entry,
                fuel,
                state,
            } => {
                let admission = self
                    .graph_loops
                    .as_deref()
                    .and_then(|graph| {
                        graph.admissions.values().find(|admission| {
                            admission.instance == *instance && admission.opening == *opening
                        })
                    })
                    .ok_or_else(|| {
                        invalid("a Graph Opened has no exact retained boundary admission")
                    })?;
                let spec = self.plan.nodes[owner.index()]
                    .loop_spec()
                    .ok_or_else(|| invalid("a Graph opening has no Loop specification"))?;
                let expected = match spec.fuel.as_ref().map(|fuel| &fuel.resolved) {
                    Some(crate::value::Value::Int(fuel)) if *fuel > 0 => Some(*fuel as u64),
                    Some(crate::value::Value::Uint(fuel)) if *fuel > 0 => Some(*fuel),
                    None => spec
                        .proof
                        .as_ref()
                        .map(|proof| {
                            super::loop_manager::entry_measure_budget(
                                proof,
                                &admission.delivery.envelope,
                                &admission.instance,
                            )
                        })
                        .transpose()?,
                    _ => None,
                };
                if *run != protocol::run_ref(instance, opening)
                    || packet.context != self.graph_context(&admission.delivery)
                    || expected != Some(*fuel)
                    || entry
                        != self
                            .scheduler
                            .mailboxes
                            .routes
                            .port(admission.delivery.edge)
                    || *state != admission.delivery.envelope
                    || record.cause != Some(state.meta().sys().id())
                    || !record.consumed.is_empty()
                    || !record.routes.is_empty()
                    || !record.emissions.is_empty()
                    || !packet.routes.is_empty()
                    || !packet.consumed.is_empty()
                    || !record.deadline_ids.is_empty()
                    || record.deadlines.is_some()
                {
                    return Err(invalid(
                        "a Graph Opened contradicts its admission or plan fuel",
                    ));
                }
            }
            Fact::Admitted {
                run,
                iteration,
                admission,
                envelope,
            } => {
                let current = self
                    .loop_manager
                    .as_deref()
                    .and_then(|fold| fold.run(*run))
                    .ok_or_else(|| invalid("a Graph Admitted has no retained opening"))?;
                if *iteration != current.iteration
                    || packet.context != current.enclosing
                    || *admission != current.admission
                    || !self.graph_admission_is_head(*run)
                    || record.cause != Some(envelope.meta().sys().id())
                    || !record.emissions.is_empty()
                    || !packet.consumed.is_empty()
                    || !record.deadline_ids.is_empty()
                    || current.due_at.is_some_and(|due| due > resume_at)
                    || *envelope
                        != super::loop_manager::application_envelope(
                            journal,
                            self.graph_version,
                            current,
                        )?
                {
                    return Err(invalid(
                        "a Graph Admitted contradicts its retained state or deadline",
                    ));
                }
                let current = current.clone();
                if let Some(due) = current.due_at {
                    self.now = self.now.max(due);
                }
                let opening = if *iteration == 0 {
                    let opening = self
                        .graph_loops
                        .as_deref()
                        .and_then(|graph| {
                            graph.admissions.iter().find(|(_, admission)| {
                                protocol::run_ref(&admission.instance, &admission.opening) == *run
                            })
                        })
                        .ok_or_else(|| {
                            invalid("a Graph Admitted has no unconsumed boundary delivery")
                        })?;
                    let expected = crate::journal::ConsumedPosition {
                        edge: self
                            .scheduler
                            .mailboxes
                            .routes
                            .text(opening.1.delivery.edge)
                            .to_string(),
                        source: opening.1.delivery.source_instance.clone(),
                        seq: opening.1.delivery.seq,
                    };
                    if record.consumed.as_slice() != [expected] {
                        return Err(invalid(
                            "a Graph Admitted does not consume its exact boundary cursor",
                        ));
                    }
                    Some(*opening.0)
                } else {
                    if !record.consumed.is_empty() {
                        return Err(invalid(
                            "a recurrent Graph Admitted cannot consume another opening",
                        ));
                    }
                    None
                };
                let source = Endpoint {
                    node: owner,
                    port: current.entry.clone(),
                };
                let mut candidates = BTreeMap::new();
                let routes = self.prepare_graph_routes(
                    admissions,
                    &source,
                    Some(&record.instance),
                    envelope,
                    &mut candidates,
                    true,
                )?;
                self.check_room_for_routes(core::iter::once(routes.as_slice()))?;
                let mut expected: Vec<_> = routes
                    .iter()
                    .filter_map(|route| {
                        route.target.as_ref().map(|target| RoutedDelivery {
                            delivery: envelope.meta().sys().id(),
                            edge: self.prepared_edge_text(route),
                            target: target.reference.clone(),
                        })
                    })
                    .collect();
                crate::sort::by(&mut expected, Ord::cmp);
                let context: Vec<_> = current
                    .enclosing
                    .iter()
                    .copied()
                    .chain(core::iter::once(*run))
                    .collect();
                let contexts =
                    self.graph_route_contexts(&context, &routes, envelope.meta().sys().id());
                if record.routes != expected || packet.routes != contexts {
                    return Err(invalid(
                        "Graph expansion disagrees with its retained routes or contexts",
                    ));
                }
                self.check_recovered_delivery_deadlines(
                    index,
                    record.deadlines.as_deref(),
                    &self.route_deadlines(&routes, &candidates, envelope),
                )?;
                if let Some(graph) = self.graph_loops.as_deref_mut() {
                    if let Some(opening) = opening {
                        graph.admissions.remove(&opening);
                        graph.contexts.remove(&opening);
                    }
                    graph.contexts.extend(
                        contexts
                            .into_iter()
                            .map(|route| (route.delivery, route.runs)),
                    );
                }
                self.route_prepared(routes, &candidates, envelope, Some(&record.instance));
            }
            fact => {
                if matches!(fact, Fact::Expired { .. })
                    && !matches!(record.emissions.as_slice(), [emission]
                    if self.plan.nodes[owner.index()].loop_spec().and_then(|spec| spec.expired.as_ref())
                        .is_some_and(|target| target.port == emission.port
                            && emission.envelope.data().materialized_value()
                                .is_some_and(|value| target.ty.accepts(value))))
                {
                    return Err(invalid(
                        "Loop exhaustion changed its resolved host terminal",
                    ));
                }
                let run = fact.run();
                let current = self
                    .loop_manager
                    .as_deref()
                    .and_then(|fold| fold.run(run))
                    .ok_or_else(|| invalid("a Graph transition has no retained run"))?;
                let command = current
                    .pending
                    .as_ref()
                    .ok_or_else(|| invalid("a Graph transition has no produced command"))?;
                if self.graph_run_has_work(run)
                    || packet.context != current.enclosing
                    || !record.consumed.is_empty()
                    || record.cause != Some(command.value.cause())
                    || packet.consumed.as_slice() != [command.reference]
                {
                    return Err(invalid(
                        "a Graph command was consumed before causal quiescence",
                    ));
                }
                let mut deadlines = Vec::new();
                if let Fact::Advanced {
                    to_iteration,
                    due_at,
                    command,
                    ..
                } = fact
                {
                    let expected = self
                        .loop_delay_for(owner, *to_iteration)?
                        .map(|delay| self.now + Duration::from_nanoseconds(delay));
                    if *due_at != expected {
                        return Err(invalid("a Graph recurrence changed its logical delay"));
                    }
                    if let Some(due_at) = due_at {
                        deadlines.push(crate::journal::deadline::Deadline {
                            kind: crate::journal::DeadlineKind::RecurrenceDelay,
                            reference: protocol::admission_ref(run, *to_iteration, *command),
                            due_at: *due_at,
                        });
                    }
                }
                let prepared =
                    self.prepare_graph_emissions(admissions, owner, &record.instance, record)?;
                let mut expected = self.routed_deliveries(&prepared);
                crate::sort::by(&mut expected, Ord::cmp);
                if expected != record.routes
                    || record.instance_commands != Self::retained_commands(&prepared.commands)
                    || packet.routes != prepared.contexts
                    || (!matches!(fact, Fact::Expired { .. }) && !record.emissions.is_empty())
                {
                    return Err(invalid("a Graph transition changed its expiry routes"));
                }
                deadlines.extend(self.emission_deadlines(&prepared));
                if record
                    .deadlines
                    .as_deref()
                    .map_or(&[][..], |schedule| schedule.items())
                    != deadlines
                {
                    return Err(invalid(
                        "Graph transition deadlines contradict its retained obligations",
                    ));
                }
                if let Fact::Advanced {
                    to_iteration,
                    command,
                    due_at: Some(due_at),
                    ..
                } = fact
                {
                    self.scheduler.schedule(
                        *due_at,
                        Obligation::LoopDelay {
                            owner,
                            instance: record.instance.clone(),
                            run,
                            iteration: *to_iteration,
                            state: protocol::admission_ref(run, *to_iteration, *command),
                        },
                    );
                }
                self.route_graph_emissions(owner, &record.instance, prepared);
            }
        }
        Ok(())
    }
}

// Source routing orders Executors before Graph boundaries, then by path and
// port. This order remains stable when the Node table is laid out differently.
fn endpoint_order<'a>(
    plan: &'a crate::plan::ExecutionPlan,
    endpoint: &'a Endpoint,
) -> (bool, &'a node::OwnerPath, &'a node::Port) {
    let node = &plan.nodes[endpoint.node.index()];
    (node.kind() == node::Kind::Graph, &node.path, &endpoint.port)
}

fn destination_order(
    plan: &crate::plan::ExecutionPlan,
    left: &Destination,
    right: &Destination,
) -> core::cmp::Ordering {
    let owner = |index: node::NodeIndex| {
        let node = &plan.nodes[index.index()];
        (node.kind() == node::Kind::Graph, &node.path)
    };
    match (left, right) {
        (Destination::Port(left), Destination::Port(right)) => {
            endpoint_order(plan, left).cmp(&endpoint_order(plan, right))
        }
        (Destination::LoopCommand(left), Destination::LoopCommand(right)) => {
            (owner(left.owner), left.kind).cmp(&(owner(right.owner), right.kind))
        }
        (Destination::InstanceStop(left), Destination::InstanceStop(right)) => {
            (&plan.nodes[left.scope.index()].path, owner(left.owner))
                .cmp(&(&plan.nodes[right.scope.index()].path, owner(right.owner)))
        }
        // Different destination variants keep their explicit canonical order.
        _ => left.cmp(right),
    }
}

fn endpoint_text(plan: &crate::plan::ExecutionPlan, endpoint: &Endpoint) -> String {
    format!(
        "{}.{}",
        plan.nodes[endpoint.node.index()].path,
        endpoint.port
    )
}

fn graph_error(owner: &node::OwnerPath, reason: &'static str) -> ExecutionFault {
    ExecutionFault::InvalidLoopDecision {
        owner: owner.clone(),
        reason,
    }
}
