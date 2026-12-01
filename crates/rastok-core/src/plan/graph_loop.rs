//! Conservative control proof for spatial Executor applications. Counts are
//! saturated at two: the proof distinguishes silence, one verdict and conflict.

use super::*;
use crate::connector::CallSemantics;
use crate::connector::FrameProduction;
use crate::instance;
use crate::node;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::ToString;
use alloc::{format, vec};

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Outcome {
    terminal: bool,
    other: u8,
    again: BTreeSet<Endpoint>,
    visible_calls: BTreeSet<node::Path>,
    joins: BTreeMap<Endpoint, u8>,
    retries: BTreeSet<node::OwnerPath>,
}

// Build variable-size proof sets by insertion: collect buffers a Vec and
// links its sorting code for each element type on the embedded target.
// Insertion preserves the same ordered, deduplicated proof without that code.
type Outcomes = BTreeSet<Outcome>;

// Independent joins and nested retries can otherwise multiply proof states
// exponentially. Reaching this bound refuses the proof, never approximates it.
const MAX_GRAPH_LOOP_OUTCOMES: usize = 1024;

fn proof_limit(owner: &Node) -> PlanValidationError {
    PlanValidationError::InvalidLoopControl {
        owner: owner.path.to_string(),
        path: "proof".into(),
        detail: "the Graph Loop control proof exceeds 1024 distinct outcomes",
    }
}

fn empty() -> Outcomes {
    BTreeSet::from([Outcome {
        terminal: false,
        other: 0,
        again: BTreeSet::new(),
        visible_calls: BTreeSet::new(),
        joins: BTreeMap::new(),
        retries: BTreeSet::new(),
    }])
}
fn combine(left: &Outcomes, right: &Outcomes) -> Option<Outcomes> {
    let mut combined = Outcomes::new();
    for left in left {
        for right in right {
            let mut joins = left.joins.clone();
            for (input, count) in &right.joins {
                let total = joins.entry(input.clone()).or_default();
                *total = total.saturating_add(*count).min(2);
            }
            let mut again = BTreeSet::new();
            again.extend(left.again.union(&right.again).cloned());
            let mut visible_calls = BTreeSet::new();
            visible_calls.extend(left.visible_calls.union(&right.visible_calls).cloned());
            let mut retries = BTreeSet::new();
            retries.extend(left.retries.union(&right.retries).cloned());
            combined.insert(Outcome {
                terminal: left.terminal || right.terminal,
                other: left.other.saturating_add(right.other).min(2),
                again,
                visible_calls,
                joins,
                retries,
            });
            if combined.len() > MAX_GRAPH_LOOP_OUTCOMES {
                return None;
            }
        }
    }
    Some(combined)
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Work {
    Source(Endpoint, Option<String>),
    Input(Endpoint),
}

pub(super) fn validate(
    plan: &ExecutionPlan,
    owner: &Node,
) -> Result<Vec<LoopRepeatWarning>, PlanValidationError> {
    let error = |path, detail| PlanValidationError::InvalidLoopControl {
        owner: owner.path.to_string(),
        path,
        detail,
    };
    let Some(spec) = owner.loop_spec() else {
        return Ok(Vec::new());
    };
    if plan
        .handlers()
        .filter(|(handler_owner, _)| {
            plan.nodes[handler_owner.index()]
                .path
                .segments()
                .starts_with(owner.path.segments())
        })
        .any(|(_, handler)| matches!(handler.activation, node::HandlerActivation::Lifecycle(_)))
    {
        return Err(error(
            "application".into(),
            "a Graph Loop application cannot depend on a lifecycle handler",
        ));
    }
    for node in plan
        .nodes
        .iter()
        .filter(|node| node.path.segments().starts_with(owner.path.segments()))
    {
        if let Some(connector) = node.connector() {
            if connector.call_semantics().is_none() {
                return Err(error(
                    node.path.to_string(),
                    "a Graph Loop application requires a finite outbound Call profile",
                ));
            }
            if !matches!(connector.attribute("timeout"), Some(AttrSetting::Value(Value::Duration(ns))) if *ns > 0)
            {
                return Err(error(
                    format!("{}.timeout", node.path),
                    "an outbound Call in Loop needs a positive timeout known before execution",
                ));
            }
        }
    }
    for (_, handler) in plan.handlers().filter(|(handler_owner, _)| {
        plan.nodes[handler_owner.index()]
            .path
            .segments()
            .starts_with(owner.path.segments())
    }) {
        if let node::HandlerActivation::Join {
            within_ns, last, ..
        } = &handler.activation
            && (handler.guard.is_some() || within_ns.is_some() || last.is_some())
        {
            return Err(error(
                "join".into(),
                "a retained or expiring join needs a finite per-run completion proof",
            ));
        }
    }
    let owner_index = plan
        .nodes
        .iter()
        .position(|candidate| candidate.path == owner.path)
        .map(|index| NodeIndex::new(index as u32))
        .ok_or(PlanValidationError::MissingRootOwner)?;
    let entry = Endpoint {
        node: owner_index,
        port: spec.entry.clone(),
    };
    let in_scope = |endpoint: &Endpoint| {
        plan.nodes[endpoint.node.index()]
            .path
            .segments()
            .starts_with(owner.path.segments())
    };
    for route in plan.reference_routes() {
        for destination in sets(&route.selection).into_iter().flatten() {
            if let Destination::Port(target) = destination
                && in_scope(target)
                && *target != entry
                && !in_scope(&route.source)
            {
                return Err(error(
                    "context".into(),
                    "a Graph Loop descendant must receive its context through the recurrent entry",
                ));
            }
        }
    }
    if let Some(child) = plan.nodes.iter().find(|child| {
        child.path != owner.path
            && child.path.segments().starts_with(owner.path.segments())
            && child.instance.lifetime != instance::Lifetime::Persistent
    }) {
        return Err(error(
            format!("{}.lifetime", child.path),
            "Graph Loop descendant-local stopping requires obligation qualification",
        ));
    }
    let root = Work::Source(entry, None);
    let mut cache = BTreeMap::<Work, Outcomes>::new();
    let mut visiting = BTreeSet::new();
    let mut pending = vec![(root.clone(), false)];
    while let Some((work, expanded)) = pending.pop() {
        if cache.contains_key(&work) {
            continue;
        }
        let mut dependencies = BTreeSet::new();
        let nested = nested_host(plan, owner, &work);
        if let Some(nested) = nested
            && nested
                .loop_spec()
                .is_some_and(|spec| spec.proof.is_none() || spec.fuel.is_some())
        {
            dependencies.insert(expiry_work(plan, nested)?);
        }
        match &work {
            Work::Source(source, case) => {
                for rule in plan
                    .reference_routes()
                    .filter(|rule| rule.source == *source)
                {
                    for destination in sets(&rule.selection).into_iter().flatten() {
                        if let Some(next) =
                            dependency(plan, destination, &owner.path, case.as_deref())
                        {
                            dependencies.insert(next);
                        }
                    }
                }
            }
            Work::Input(input) => {
                if let Some((node, call)) = input_call(plan, input) {
                    for port in &node.ports {
                        if call
                            .frame_production(port.port.name())
                            .is_some_and(|production| production != FrameProduction::Never)
                        {
                            dependencies.insert(Work::Source(
                                Endpoint {
                                    node: input.node,
                                    port: port.port.clone(),
                                },
                                None,
                            ));
                        }
                    }
                    for (case, _) in call.terminal_cases() {
                        dependencies.insert(Work::Source(
                            Endpoint {
                                node: input.node,
                                port: node::Port::new(call.terminal()).map_err(|_| {
                                    error("terminal".into(), "a Call terminal must be a port")
                                })?,
                            },
                            Some((*case).into()),
                        ));
                    }
                } else {
                    let (_, handler) = input_handler(plan, input).ok_or_else(|| {
                        error(
                            format!("{:?}", input),
                            "an internal Loop input has no finite application handler",
                        )
                    })?;
                    if matches!(&handler.activation, node::HandlerActivation::Join { ports, .. } if ports.first() != Some(&input.port))
                    {
                        dependencies.clear();
                    } else {
                        for (port, expression) in
                            handler.dispatch.steps().flat_map(DispatchStep::emissions)
                        {
                            if !matches!(expression, EmitValue::Nothing) {
                                dependencies.insert(Work::Source(
                                    Endpoint {
                                        node: input.node,
                                        port: port.clone(),
                                    },
                                    None,
                                ));
                            }
                        }
                    }
                }
            }
        }
        if !expanded {
            if !visiting.insert(work.clone()) {
                return Err(error(
                    "routing".into(),
                    "Loop application routing contains a spatial cycle",
                ));
            }
            pending.push((work.clone(), true));
            pending.extend(
                dependencies
                    .into_iter()
                    .filter(|dependency| !cache.contains_key(dependency))
                    .map(|dependency| (dependency, false)),
            );
            continue;
        }
        let outcomes = match &work {
            Work::Source(source, case) => {
                let mut total = empty();
                for rule in plan
                    .reference_routes()
                    .filter(|rule| rule.source == *source)
                {
                    let mut alternatives = Outcomes::new();
                    let selections = match (&rule.selection, case) {
                        (RouteSelection::Cases(arms), Some(case)) => arms
                            .iter()
                            .filter(|arm| arm.cases.contains(case))
                            .map(|arm| arm.destinations.as_slice())
                            .collect(),
                        _ => sets(&rule.selection),
                    };
                    for destinations in selections {
                        let mut arm = empty();
                        for destination in destinations {
                            let next = match destination {
                                Destination::InstanceStop(target)
                                    if target.owner == owner_index => {
                                    BTreeSet::from([Outcome { terminal: false, other: 1, again: BTreeSet::new(),
                                        visible_calls: BTreeSet::new(), joins: BTreeMap::new(), retries: BTreeSet::new() }])
                                }
                                Destination::InstanceStop(_) => return Err(error(
                                    "routing".into(),
                                    "a child-only closure inside a Loop application requires the deferred lifecycle-dependent control proof; close the Loop scope or route closure from its enclosing Graph",
                                )),
                                Destination::Discard => empty(),
                                Destination::LoopCommand(command)
                                    if command.owner == owner_index =>
                                {
                                    BTreeSet::from([Outcome {
                                        terminal: false, other: 1,
                                        again: if command.kind == LoopCommandKind::Again { BTreeSet::from([source.clone()]) } else { BTreeSet::new() },
                                        visible_calls: BTreeSet::new(),
                                        joins: BTreeMap::new(),
                                        retries: BTreeSet::new(),
                                    }])
                                }
                                Destination::LoopCommand(command) => {
                                    let target = plan.nodes[command.owner.index()].path.clone();
                                    if !target.segments().starts_with(owner.path.segments()) {
                                        return Err(error("command".into(), "a command escapes its active Loop context"));
                                    }
                                    let mut outcomes = Outcomes::new();
                                    outcomes.extend(empty().into_iter().map(|mut outcome| {
                                        if command.kind != LoopCommandKind::Done { outcome.retries.insert(target.clone()); }
                                        outcome
                                    }));
                                    outcomes
                                }
                                Destination::Port(target)
                                    if target.node == owner_index =>
                                {
                                    if target.port == spec.entry {
                                        return Err(error(
                                            "entry".into(),
                                            "a Loop recurrence cannot be a spatial entry edge",
                                        ));
                                    }
                                    BTreeSet::from([Outcome {
                                        terminal: spec.terminals.contains(&target.port),
                                        other: 0,
                                        again: BTreeSet::new(),
                                        visible_calls: BTreeSet::new(),
                                        joins: BTreeMap::new(),
                                        retries: BTreeSet::new(),
                                    }])
                                }
                                Destination::Port(_) => dependency(plan, destination, &owner.path, case.as_deref())
                                    .and_then(|work| cache.get(&work))
                                    .cloned()
                                    .ok_or_else(|| {
                                        error(
                                            "routing".into(),
                                            "a Graph route leaves its causal application without a boundary",
                                        )
                                    })?,
                            };
                            arm = combine(&arm, &next).ok_or_else(|| proof_limit(owner))?;
                        }
                        alternatives.extend(arm);
                        if alternatives.len() > MAX_GRAPH_LOOP_OUTCOMES {
                            return Err(proof_limit(owner));
                        }
                    }
                    total = combine(&total, &alternatives).ok_or_else(|| proof_limit(owner))?;
                }
                total
            }
            Work::Input(input) => {
                if let Some((node, call)) = input_call(plan, input) {
                    call_outcomes(node, input, call, &cache).ok_or_else(|| {
                        error(
                            node.path.to_string(),
                            "a Call output lost its derived routes",
                        )
                    })?
                } else {
                    let (handler_owner, handler) = input_handler(plan, input).ok_or_else(|| {
                        error("input".into(), "an internal Loop input lost its handler")
                    })?;
                    let joined = matches!(handler.activation, node::HandlerActivation::Join { .. });
                    let secondary = matches!(&handler.activation, node::HandlerActivation::Join { ports, .. } if ports.first() != Some(&input.port));
                    let mut alternatives = Outcomes::new();
                    if secondary {
                        alternatives = empty();
                    } else {
                        for leaf in handler.dispatch.decisions() {
                            let Dispatch::Linear(steps) = leaf else {
                                continue;
                            };
                            let mut total = empty();
                            for step in steps {
                                if let DispatchStep::LoopCommand(command) = step {
                                    let host = &plan.nodes[handler_owner.index()];
                                    if host.loop_spec().is_none() {
                                        return Err(error(
                                            "command".into(),
                                            "a direct command requires an owning Loop Executor",
                                        ));
                                    }
                                    if !matches!(command, LoopCommand::Done) {
                                        let mut updated = Outcomes::new();
                                        updated.extend(total.into_iter().map(|mut outcome| {
                                            outcome.retries.insert(host.path.clone());
                                            outcome
                                        }));
                                        total = updated;
                                    }
                                }
                                for (port, _) in step.emissions().filter(|(_, expression)| {
                                    !matches!(expression, EmitValue::Nothing)
                                }) {
                                    let source = Work::Source(
                                        Endpoint {
                                            node: input.node,
                                            port: port.clone(),
                                        },
                                        None,
                                    );
                                    let next = cache.get(&source).ok_or_else(|| {
                                        error(
                                            "output".into(),
                                            "a produced output has no derived route",
                                        )
                                    })?;
                                    total =
                                        combine(&total, next).ok_or_else(|| proof_limit(owner))?;
                                }
                            }
                            // A child transaction coalesces its own terminal crossings;
                            // two different child transactions never coalesce verdicts.
                            alternatives.extend(total.into_iter().map(|outcome| Outcome {
                                terminal: false,
                                other: (outcome.other + u8::from(outcome.terminal)).min(2),
                                ..outcome
                            }));
                            if alternatives.len() > MAX_GRAPH_LOOP_OUTCOMES {
                                return Err(proof_limit(owner));
                            }
                        }
                    }
                    if joined {
                        let mut updated = Outcomes::new();
                        updated.extend(alternatives.into_iter().map(|mut outcome| {
                            outcome
                                .joins
                                .entry(input.clone())
                                .and_modify(|count| *count = count.saturating_add(1).min(2))
                                .or_insert(1);
                            outcome
                        }));
                        alternatives = updated;
                    }
                    alternatives
                }
            }
        };
        let outcomes = if let Some(nested) = nested {
            nested_outcomes(plan, nested, &outcomes, &cache)?
        } else {
            outcomes
        };
        visiting.remove(&work);
        cache.insert(work, outcomes);
    }
    if cache.get(&root).is_none_or(|outcomes| {
        outcomes.is_empty()
            || outcomes
                .iter()
                .any(|outcome| outcome.other + u8::from(outcome.terminal) != 1)
    }) {
        return Err(error(
            "entry".into(),
            "each spatial Loop application must select exactly one verdict on every Dispatch path",
        ));
    }
    for outcome in cache.get(&root).into_iter().flatten() {
        for input in outcome.joins.keys() {
            let Some((
                _,
                Handler {
                    activation: node::HandlerActivation::Join { ports, .. },
                    ..
                },
            )) = input_handler(plan, input)
            else {
                continue;
            };
            if ports.iter().any(|port| {
                outcome.joins.get(&Endpoint {
                    node: input.node,
                    port: port.clone(),
                }) != Some(&1)
            }) {
                return Err(error(
                    "join".into(),
                    "each Loop application must supply exactly one candidate to every join input",
                ));
            }
        }
    }
    let mut warnings = BTreeSet::new();
    for outcome in cache.get(&root).into_iter().flatten() {
        for source in &outcome.again {
            for connector in &outcome.visible_calls {
                warnings.insert(LoopRepeatWarning {
                    owner: owner.path.clone(),
                    source: source.clone(),
                    connector: node::OwnerPath::from(connector),
                });
            }
        }
    }
    Ok(warnings.into_iter().collect())
}

fn sets(selection: &RouteSelection) -> Vec<&[Destination]> {
    match selection {
        RouteSelection::All(set) => vec![set],
        RouteSelection::Cases(arms) => arms.iter().map(|arm| arm.destinations.as_slice()).collect(),
    }
}

fn dependency(
    plan: &ExecutionPlan,
    destination: &Destination,
    scope: &node::OwnerPath,
    case: Option<&str>,
) -> Option<Work> {
    let Destination::Port(target) = destination else {
        return None;
    };
    let owner = &plan.nodes[target.node.index()];
    if !owner.path.segments().starts_with(scope.segments()) {
        return None;
    }
    match owner.kind() {
        node::Kind::Operator | node::Kind::Connector => Some(Work::Input(target.clone())),
        node::Kind::Graph if owner.path != *scope => {
            Some(Work::Source(target.clone(), case.map(String::from)))
        }
        node::Kind::Graph => None,
    }
}

fn input_call<'a>(plan: &'a ExecutionPlan, input: &Endpoint) -> Option<(&'a Node, CallSemantics)> {
    let node = plan.nodes.get(input.node.index())?;
    let call = node.connector()?.call_semantics()?;
    (input.port.name() == call.request()).then_some((node, call))
}

fn call_outcomes(
    node: &Node,
    input: &Endpoint,
    call: CallSemantics,
    cache: &BTreeMap<Work, Outcomes>,
) -> Option<Outcomes> {
    let connector = node.connector()?;
    let path = node.executor_path()?;
    let mut alternatives = Outcomes::new();
    for (case, visibility) in call.terminal_cases() {
        let terminal = Work::Source(
            Endpoint {
                node: input.node,
                port: node::Port::new(call.terminal()).ok()?,
            },
            Some((*case).into()),
        );
        let mut total = cache.get(&terminal)?.clone();
        for port in &node.ports {
            let source = Work::Source(
                Endpoint {
                    node: input.node,
                    port: port.port.clone(),
                },
                None,
            );
            let frames = match call.frame_production(port.port.name()) {
                Some(FrameProduction::ExactlyOneOn(cases)) if cases.contains(case) => {
                    cache.get(&source)?.clone()
                }
                Some(FrameProduction::ZeroOrMore) => {
                    // The finite saturated algebra reaches a fixed point for
                    // any stream length, including zero. Frames never imply
                    // an at-most-one verdict merely because a mock sent one.
                    let one = cache.get(&source)?;
                    let mut repeated = empty();
                    loop {
                        let mut next = combine(&repeated, one)?;
                        next.extend(repeated.iter().cloned());
                        if next.len() > MAX_GRAPH_LOOP_OUTCOMES {
                            return None;
                        }
                        if next == repeated {
                            break repeated;
                        }
                        repeated = next;
                    }
                }
                _ => continue,
            };
            total = combine(&total, &frames)?;
        }
        // These Contracts publish the frames and terminal in one atomic
        // Connector transaction. Only its own boundary crossings coalesce.
        alternatives.extend(total.into_iter().map(|mut outcome| {
            if !visibility.allows_repetition(connector.is_idempotent()) {
                outcome.visible_calls.insert(path.clone());
            }
            Outcome {
                terminal: false,
                other: (outcome.other + u8::from(outcome.terminal)).min(2),
                ..outcome
            }
        }));
        if alternatives.len() > MAX_GRAPH_LOOP_OUTCOMES {
            return None;
        }
    }
    Some(alternatives)
}

fn input_handler<'a>(
    plan: &'a ExecutionPlan,
    input: &Endpoint,
) -> Option<(NodeIndex, &'a Handler)> {
    let slot = input.node;
    plan.nodes[slot.index()]
        .handlers()
        .iter()
        .find(|handler| match &handler.activation {
            node::HandlerActivation::Port(port) => *port == input.port,
            node::HandlerActivation::Join { ports, .. } => ports.contains(&input.port),
            _ => false,
        })
        .map(|handler| (slot, handler))
}

fn nested_host<'a>(plan: &'a ExecutionPlan, scope: &Node, work: &Work) -> Option<&'a Node> {
    let endpoint = match work {
        Work::Source(endpoint, _)
            if plan.nodes[endpoint.node.index()].kind() == node::Kind::Graph =>
        {
            endpoint
        }
        Work::Input(endpoint) => endpoint,
        _ => return None,
    };
    let owner = &plan.nodes[endpoint.node.index()];
    (owner.path != scope.path
        && owner.path.segments().starts_with(scope.path.segments())
        && owner
            .loop_spec()
            .is_some_and(|spec| spec.entry == endpoint.port))
    .then_some(owner)
}

fn expiry_work(plan: &ExecutionPlan, owner: &Node) -> Result<Work, PlanValidationError> {
    let port = owner
        .loop_spec()
        .and_then(|spec| spec.expired.as_ref())
        .map(|expired| expired.port.clone())
        .ok_or_else(|| PlanValidationError::InvalidLoopControl {
            owner: owner.path.to_string(),
            path: "Loop.expired".into(),
            detail: "invalid expiry port",
        })?;
    let index = plan
        .nodes
        .iter()
        .position(|candidate| candidate.path == owner.path)
        .ok_or(PlanValidationError::MissingRootOwner)?;
    Ok(Work::Source(
        Endpoint {
            node: NodeIndex::new(index as u32),
            port,
        },
        Some(String::from("LoopExpired")),
    ))
}

fn nested_outcomes(
    plan: &ExecutionPlan,
    owner: &Node,
    application: &Outcomes,
    cache: &BTreeMap<Work, Outcomes>,
) -> Result<Outcomes, PlanValidationError> {
    let Some(spec) = owner.loop_spec() else {
        return Ok(application.clone());
    };
    let fuel = spec.fuel.as_ref().and_then(|fuel| match fuel.resolved {
        Value::Int(n) if n > 0 => Some(n as u64),
        Value::Uint(n) if n > 0 => Some(n),
        _ => None,
    });
    let mut terminal = Outcomes::new();
    let mut recurrent = Outcomes::new();
    for mut outcome in application.iter().cloned() {
        // Inner join cardinality is proved in its own application, not summed
        // over that run when proving the enclosing application.
        outcome.joins.retain(|input, _| {
            let path = plan.nodes[input.node.index()].path.segments();
            !path.starts_with(owner.path.segments())
        });
        if outcome.retries.remove(&owner.path) {
            recurrent.insert(outcome);
        } else {
            terminal.insert(outcome);
        }
    }
    let mut accumulated = empty();
    let mut result = Outcomes::new();
    let mut iteration = 0;
    loop {
        result.extend(combine(&accumulated, &terminal).ok_or_else(|| proof_limit(owner))?);
        if result.len() > MAX_GRAPH_LOOP_OUTCOMES {
            return Err(proof_limit(owner));
        }
        let next = combine(&accumulated, &recurrent).ok_or_else(|| proof_limit(owner))?;
        iteration += 1;
        if fuel == Some(iteration) || next == accumulated || next.is_empty() {
            if fuel.is_some()
                && !next.is_empty()
                && let Some(expired) = cache.get(&expiry_work(plan, owner)?)
            {
                result.extend(combine(&next, expired).ok_or_else(|| proof_limit(owner))?);
                if result.len() > MAX_GRAPH_LOOP_OUTCOMES {
                    return Err(proof_limit(owner));
                }
            }
            break;
        }
        accumulated = next;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combined_proofs_preserve_unions_and_saturated_counts() {
        let endpoint = |index| Endpoint {
            node: NodeIndex::new(index),
            port: node::Port::new("in").unwrap(),
        };
        let path = |name| node::Path::new([name]).unwrap();
        let owner = |name| node::OwnerPath::new([name]).unwrap();
        let left = Outcome {
            terminal: false,
            other: 1,
            again: BTreeSet::from([endpoint(1), endpoint(2)]),
            visible_calls: BTreeSet::from([path("a"), path("b")]),
            joins: BTreeMap::from([(endpoint(1), 1), (endpoint(2), 1)]),
            retries: BTreeSet::from([owner("a"), owner("b")]),
        };
        let right = Outcome {
            terminal: true,
            other: 2,
            again: BTreeSet::from([endpoint(2), endpoint(3)]),
            visible_calls: BTreeSet::from([path("b"), path("c")]),
            joins: BTreeMap::from([(endpoint(2), 2), (endpoint(3), 1)]),
            retries: BTreeSet::from([owner("b"), owner("c")]),
        };
        let expected = Outcomes::from([Outcome {
            terminal: true,
            other: 2,
            again: BTreeSet::from([endpoint(1), endpoint(2), endpoint(3)]),
            visible_calls: BTreeSet::from([path("a"), path("b"), path("c")]),
            joins: BTreeMap::from([(endpoint(1), 1), (endpoint(2), 2), (endpoint(3), 1)]),
            retries: BTreeSet::from([owner("a"), owner("b"), owner("c")]),
        }]);
        let left = Outcomes::from([left]);
        let right = Outcomes::from([right]);
        assert!(combine(&left, &right).unwrap() == expected);
        assert!(combine(&right, &left).unwrap() == expected);
        assert!(combine(&left, &empty()).unwrap() == left);
        assert!(combine(&Outcomes::new(), &right).unwrap().is_empty());
    }

    #[test]
    fn combined_proofs_deduplicate_equal_results() {
        let mut alternative = empty().pop_first().unwrap();
        alternative
            .retries
            .insert(node::OwnerPath::new(["child"]).unwrap());
        let right = Outcomes::from([alternative.clone()]);
        let mut left = empty();
        left.insert(alternative);
        assert!(combine(&left, &right).unwrap() == right);
    }

    #[test]
    fn independent_choices_refuse_before_the_proof_state_explodes() {
        let mut accumulated = empty();
        for index in 0..10 {
            let mut choice = empty();
            let mut selected = empty().pop_first().unwrap();
            selected
                .retries
                .insert(node::OwnerPath::new([format!("child{index}")]).unwrap());
            choice.insert(selected);
            accumulated = combine(&accumulated, &choice).unwrap();
            assert_eq!(accumulated.len(), 1 << (index + 1));
        }
        let mut choice = empty();
        let mut selected = empty().pop_first().unwrap();
        selected
            .retries
            .insert(node::OwnerPath::new(["extra"]).unwrap());
        choice.insert(selected);
        assert!(combine(&accumulated, &choice).is_none());
        assert_eq!(accumulated.len(), MAX_GRAPH_LOOP_OUTCOMES);
    }
}
