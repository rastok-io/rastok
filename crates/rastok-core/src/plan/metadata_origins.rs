//! Source-only application metadata proof. A world origin is a witness, not
//! a package fact. The independent reader keeps its separate join check.

use super::{
    ValidatedExecutionPlan, WritableMetaField, WritableMetaRead, collect_writable_meta_reads,
    emission_meta_writes,
};
use crate::expr;
use crate::node::{HandlerActivation, NodeIndex, PortDirection};
use crate::plan::{AttrSetting, Destination, DispatchStep, EmitValue, Endpoint};
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::vec::Vec;

fn triggered_by(activation: &HandlerActivation, input: &crate::node::Port) -> bool {
    match activation {
        HandlerActivation::Port(port) => port == input,
        HandlerActivation::Join { ports, .. } => ports.contains(input),
        HandlerActivation::Lifecycle(_) => true,
    }
}

impl ValidatedExecutionPlan {
    /// Visit each required application leaf reachable from an origin that did
    /// not write it. The witness is one concrete App input or Connector output.
    /// Source tooling attaches spans. Neither encoding nor decoding calls this.
    pub fn visit_unwritten_app_reads(&self, mut visit: impl FnMut(NodeIndex, &str, &Endpoint)) {
        if self.app_schema.is_empty() {
            return;
        }
        let mut wires: BTreeMap<&Endpoint, Vec<&Endpoint>> = BTreeMap::new();
        let wired_nodes: BTreeSet<_> = self
            .edges()
            .iter()
            .filter_map(|edge| edge.to.as_ref().map(|to| to.node))
            .collect();
        // Keep passive Graph crossings visible: a Graph can read its own key
        // on entry even though composition removes the intermediate endpoint.
        for route in self.reference_routes() {
            for destination in crate::plan::composition::destinations(&route.selection) {
                if let Destination::Port(target) = destination {
                    wires.entry(&route.source).or_default().push(target);
                }
            }
        }
        let world: Vec<_> = wires
            .keys()
            .copied()
            .filter(|source| {
                let owner = &self.nodes[source.node.index()];
                owner.parent.is_none()
                    || owner.connector().is_some()
                        && (!owner.input_drives_outputs() || !wired_nodes.contains(&source.node))
            })
            .collect();

        for (field, _) in &self.app_schema {
            let leaf = WritableMetaField::App(field.clone());
            let mut visited = BTreeSet::new();
            let mut inputs: BTreeMap<&Endpoint, &Endpoint> = BTreeMap::new();
            let mut queue: VecDeque<_> = world
                .iter()
                .map(|origin| ((*origin).clone(), *origin))
                .collect();
            // Each output is expanded at most once per field. Two paths that
            // reach the same unwritten input are interchangeable witnesses.
            while let Some((out, origin)) = queue.pop_front() {
                if !visited.insert(out.clone()) {
                    continue;
                }
                for &to in wires.get(&out).into_iter().flatten() {
                    if inputs.contains_key(to) {
                        continue;
                    }
                    inputs.insert(to, origin);
                    let owner = &self.nodes[to.node.index()];
                    let mut relay = |port: &crate::node::Port| {
                        queue.push_back((
                            Endpoint {
                                node: to.node,
                                port: port.clone(),
                            },
                            origin,
                        ))
                    };
                    if owner.graph().is_some() {
                        if owner.parent.is_some() {
                            relay(&to.port);
                        }
                        continue;
                    }
                    if owner.connector().is_some() && owner.input_drives_outputs() {
                        for port in owner
                            .ports
                            .iter()
                            .filter(|p| p.direction == PortDirection::Output)
                        {
                            relay(&port.port);
                        }
                    }
                    for handler in owner
                        .handlers()
                        .iter()
                        .filter(|h| triggered_by(&h.activation, &to.port))
                    {
                        for (port, value) in
                            handler.dispatch.steps().flat_map(DispatchStep::emissions)
                        {
                            if !matches!(value, EmitValue::Nothing)
                                && !emission_meta_writes(value).contains(&leaf)
                            {
                                relay(port);
                            }
                        }
                        // An evicted join candidate is not a merged envelope.
                        if matches!(
                            handler.activation,
                            HandlerActivation::Join {
                                within_ns: Some(_),
                                ..
                            } | HandlerActivation::Join { last: Some(_), .. }
                        ) && let Some(port) = owner.ports.iter().find(|p| {
                            p.direction == PortDirection::Output && p.port.name() == "expired"
                        }) {
                            relay(&port.port);
                        }
                    }
                }
            }

            let mut inspect = |slot, origin: &Endpoint, tree: &expr::Tree| {
                let mut reads = BTreeSet::new();
                collect_writable_meta_reads(&tree.root, &mut reads);
                if reads.contains(&WritableMetaRead::Field(leaf.clone())) {
                    visit(slot, field, origin);
                }
            };
            for (slot, handler) in self.handlers() {
                if let Some((_, origin)) = inputs.iter().find(|(input, _)| {
                    input.node == slot && triggered_by(&handler.activation, &input.port)
                }) {
                    for tree in handler
                        .guard
                        .iter()
                        .chain(handler.dispatch.predicates())
                        .chain(handler.dispatch.steps().flat_map(DispatchStep::expressions))
                    {
                        inspect(slot, origin, tree);
                    }
                }
            }
            for (owner, ordinal) in self.nodes.iter().zip(0..) {
                let slot = NodeIndex::new(ordinal);
                if let Some((_, origin)) = inputs.iter().find(|(input, _)| {
                    input.node == slot
                        && owner.ports.iter().any(|port| {
                            port.port == input.port && port.direction == PortDirection::Input
                        })
                }) {
                    for tree in owner
                        .instance
                        .key
                        .iter()
                        .chain(owner.vals.iter().map(|v| &v.expr))
                    {
                        inspect(slot, origin, tree);
                    }
                    if let Some(connector) = owner.connector() {
                        for (_, setting) in &connector.attributes {
                            if let AttrSetting::Expr { expr, .. } = setting {
                                inspect(slot, origin, expr);
                            }
                        }
                    }
                }
            }
        }
    }
}
