//! Effective port types derived from a raw plan.
//!
//! Raw [`ExecutionPlan`] source pins remain `Option<DataType>`. This module is
//! the semantic firewall in front of execution: inference variables live only
//! while this function runs, and a [`ResolvedPortTable`] contains neither an
//! option nor a recovery case. Format v10 carries that total result and checks
//! it by deriving it again at decode.

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::datatype::{DataType, StructType, TypeField};
use crate::envelope::WriteTarget;
use crate::expr;
use crate::node;
use crate::node::NodeIndex;
use crate::plan::{
    Dispatch, DispatchStep, EmitValue, Endpoint, ExecutionPlan, PlanValidationError,
};
use crate::schema_annotation::AnnotationTable;
use crate::value::Value;

/// Why one effective port type holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeOrigin {
    /// Source or an instantiated connector contract fixed the type.
    Declared,
    /// Graph constraints determined the type.
    Inferred,
}

/// One port after type resolution. An effective type is mandatory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPort {
    port: node::Port,
    direction: node::PortDirection,
    ty: DataType,
    annotations: AnnotationTable,
    origin: TypeOrigin,
}

impl ResolvedPort {
    /// Port name.
    #[must_use]
    pub const fn port(&self) -> &node::Port {
        &self.port
    }

    /// Node-side direction.
    #[must_use]
    pub const fn direction(&self) -> node::PortDirection {
        self.direction
    }

    /// Effective logical payload type.
    #[must_use]
    pub const fn ty(&self) -> &DataType {
        &self.ty
    }

    /// Sparse policy metadata beside the effective logical type.
    #[must_use]
    pub const fn annotations(&self) -> &AnnotationTable {
        &self.annotations
    }

    /// Whether the effective constraint was declared or inferred.
    #[must_use]
    pub const fn origin(&self) -> TypeOrigin {
        self.origin
    }
}

/// Complete effective port tables, parallel to the plan's boundary and node
/// tables. Node rows are indexed by [`NodeIndex`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPortTable {
    boundary: Vec<ResolvedPort>,
    nodes: Vec<Vec<ResolvedPort>>,
}

impl ResolvedPortTable {
    /// Effective boundary ports that the plan actually declares or uses.
    #[must_use]
    pub fn boundary(&self) -> &[ResolvedPort] {
        &self.boundary
    }

    /// Effective ports of one plan-derived node slot.
    #[must_use]
    pub fn node(&self, slot: NodeIndex) -> Option<&[ResolvedPort]> {
        self.nodes.get(slot.index()).map(Vec::as_slice)
    }

    /// Effective type at an endpoint already proven to belong to the plan.
    #[must_use]
    pub fn endpoint_type(&self, endpoint: &Endpoint) -> Option<&DataType> {
        let row = match endpoint.node {
            NodeIndex::ROOT => self.boundary(),
            index => self.node(index)?,
        };
        row.iter()
            .find(|resolved| resolved.port == endpoint.port)
            .map(ResolvedPort::ty)
    }

    /// Effective node-port type by slot and name.
    #[must_use]
    pub fn node_port_type(&self, slot: NodeIndex, port: &node::Port) -> Option<&DataType> {
        self.node(slot)?
            .iter()
            .find(|resolved| &resolved.port == port)
            .map(ResolvedPort::ty)
    }

    pub(super) fn set_annotations(
        &mut self,
        node: Option<NodeIndex>,
        port: &node::Port,
        annotations: AnnotationTable,
    ) -> bool {
        let row = match node {
            Some(slot) => self.nodes.get_mut(slot.index()),
            None => Some(&mut self.boundary),
        };
        let Some(resolved) =
            row.and_then(|row| row.iter_mut().find(|resolved| resolved.port() == port))
        else {
            return false;
        };
        resolved.annotations = annotations;
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PortKey {
    node: Option<usize>,
    port: node::Port,
}

struct PortState {
    key: PortKey,
    direction: node::PortDirection,
    declared: Option<DataType>,
    annotations: AnnotationTable,
    produced: Option<DataType>,
    required: Option<TypeRequirement>,
}

#[derive(Clone)]
struct Flow {
    source: usize,
    target: usize,
    cases: Option<Vec<String>>,
}

struct EmissionRule<'plan> {
    input: usize,
    output: usize,
    emission: &'plan EmitValue,
    cases: Option<Vec<String>>,
}

struct ExpressionRule<'plan> {
    input: usize,
    expression: &'plan expr::Tree,
    expected: DataType,
    cases: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TypeRequirement {
    Exact(DataType),
    Struct(BTreeMap<String, TypeRequirement>),
}

struct Solver<'plan> {
    plan: &'plan ExecutionPlan,
    index: BTreeMap<PortKey, usize>,
    states: Vec<PortState>,
    flows: Vec<Flow>,
    emissions: Vec<EmissionRule<'plan>>,
    expressions: Vec<ExpressionRule<'plan>>,
}

impl<'plan> Solver<'plan> {
    fn new(plan: &'plan ExecutionPlan) -> Self {
        Self {
            plan,
            index: BTreeMap::new(),
            states: Vec::new(),
            flows: Vec::new(),
            emissions: Vec::new(),
            expressions: Vec::new(),
        }
    }

    fn ensure(
        &mut self,
        node: Option<usize>,
        port: &node::Port,
        direction: node::PortDirection,
    ) -> usize {
        let key = PortKey {
            node,
            port: port.clone(),
        };
        if let Some(index) = self.index.get(&key) {
            return *index;
        }
        let index = self.states.len();
        self.states.push(PortState {
            key: key.clone(),
            direction,
            declared: None,
            annotations: AnnotationTable::empty(),
            produced: None,
            required: None,
        });
        self.index.insert(key, index);
        index
    }

    fn endpoint(&mut self, endpoint: &Endpoint, direction: node::PortDirection) -> usize {
        self.ensure(
            (endpoint.node != NodeIndex::ROOT).then_some(endpoint.node.index()),
            &endpoint.port,
            direction,
        )
    }

    fn declare(&mut self, index: usize, ty: DataType) -> Result<(), PlanValidationError> {
        match self.states[index].declared.as_ref() {
            Some(existing) if existing != &ty => Err(self.conflict(index, existing.clone(), ty)),
            _ => {
                self.states[index].declared = Some(ty);
                Ok(())
            }
        }
    }

    fn collect(mut self) -> Result<Self, PlanValidationError> {
        for decl in self.plan.boundary() {
            let index = self.ensure(None, &decl.port, decl.direction);
            self.states[index].annotations = decl.annotations.clone();
            if let Some(ty) = &decl.ty {
                self.declare(index, ty.clone())?;
            }
        }
        for (node_index, planned) in self.plan.nodes.iter().enumerate() {
            if planned.kind() == node::Kind::Graph {
                continue;
            }
            for decl in &planned.ports {
                let index = self.ensure(Some(node_index), &decl.port, decl.direction);
                self.states[index].annotations = decl.annotations.clone();
                if let Some(ty) = &decl.ty {
                    self.declare(index, ty.clone())?;
                }
            }
            // B5 materializes resolved Connector contracts before this
            // Registry-free resolver runs. Operators carry only ports that
            // their source declares, emits, handles, or wires: no port name
            // creates a hidden producer or type here.
        }
        for edge in &self.plan.edges {
            let source = self.endpoint(&edge.from, node::PortDirection::Output);
            if let Some(target) = &edge.to {
                let target = self.endpoint(target, node::PortDirection::Input);
                self.flows.push(Flow {
                    source,
                    target,
                    cases: self.plan.edge_cases(edge),
                });
            }
        }
        for (handler_owner, handler) in self.plan.handlers() {
            let node = handler_owner;
            let node_index = node.index();
            let input_ports: Vec<node::Port> = match &handler.activation {
                node::HandlerActivation::Port(port) => alloc::vec![port.clone()],
                node::HandlerActivation::Join { ports, .. } => ports.clone(),
                node::HandlerActivation::Lifecycle(_) => self.plan.nodes[node_index]
                    .ports
                    .iter()
                    .filter(|port| port.direction == node::PortDirection::Input)
                    .map(|port| port.port.clone())
                    .collect(),
            };
            for input_port in input_ports {
                let input = self.ensure(Some(node_index), &input_port, node::PortDirection::Input);
                if let Some(guard) = &handler.guard {
                    self.expressions.push(ExpressionRule {
                        input,
                        expression: guard,
                        expected: DataType::Bool,
                        cases: None,
                    });
                }
                let mut pending = alloc::vec![(&handler.dispatch, None)];
                while let Some((dispatch, cases)) = pending.pop() {
                    let steps = match dispatch {
                        Dispatch::Linear(steps) => steps,
                        Dispatch::ClosedMatch {
                            prefix,
                            scrutinee,
                            arms,
                        } => {
                            let is_data = matches!(&scrutinee.root, expr::Expr::Path(path) if path.as_slice() == ["data"]);
                            for arm in arms {
                                let narrowed = if is_data {
                                    intersect_cases(cases.as_ref(), Some(&arm.cases))
                                } else {
                                    cases.clone()
                                };
                                pending.push((&arm.dispatch, narrowed));
                            }
                            prefix
                        }
                        Dispatch::OpenMatch {
                            prefix,
                            arms,
                            fallback,
                        } => {
                            for arm in arms {
                                self.expressions.push(ExpressionRule {
                                    input,
                                    expression: &arm.predicate,
                                    expected: DataType::Bool,
                                    cases: cases.clone(),
                                });
                                let narrowed = intersect_cases(
                                    cases.as_ref(),
                                    positive_data_cases(&arm.predicate.root).as_ref(),
                                );
                                pending.push((&arm.dispatch, narrowed));
                            }
                            pending.push((fallback, cases.clone()));
                            prefix
                        }
                    };
                    for step in steps {
                        match step {
                            DispatchStep::Emit { .. } | DispatchStep::MultiEmit { .. } => {
                                for (port, value) in step.emissions() {
                                    let output = self.ensure(
                                        Some(node_index),
                                        port,
                                        node::PortDirection::Output,
                                    );
                                    if emission_preserves_payload(value) {
                                        self.flows.push(Flow {
                                            source: input,
                                            target: output,
                                            cases: cases.clone(),
                                        });
                                    } else if !matches!(value, EmitValue::Nothing) {
                                        self.emissions.push(EmissionRule {
                                            input,
                                            output,
                                            emission: value,
                                            cases: cases.clone(),
                                        });
                                    }
                                }
                            }
                            DispatchStep::SetVar { name, value: expr } => {
                                if let Some(expected) = self.plan.nodes[node_index]
                                    .vars()
                                    .iter()
                                    .find(|cell| cell.name == *name)
                                    .map(|cell| cell.ty.clone())
                                {
                                    self.expressions.push(ExpressionRule {
                                        input,
                                        expression: expr,
                                        expected,
                                        cases: cases.clone(),
                                    });
                                }
                            }
                            DispatchStep::Let { .. }
                            | DispatchStep::Stop
                            | DispatchStep::LoopCommand(_) => {}
                        }
                    }
                }
            }
        }
        Ok(self)
    }

    fn solve(mut self) -> Result<ResolvedPortTable, PlanValidationError> {
        // Bounds can become informative in either direction. Each useful
        // pass types, widens, or narrows at least one finite type tree; the
        // product bound is deliberately generous while still making a
        // malformed foreign plan terminate deterministically.
        let limit = self
            .states
            .len()
            .saturating_mul(
                self.flows
                    .len()
                    .saturating_add(self.emissions.len())
                    .saturating_add(self.expressions.len())
                    .saturating_add(1),
            )
            .saturating_add(1);
        for _ in 0..limit {
            let mut changed = false;
            // Contract/source bounds travel first. In particular, an
            // expression reading through an explicitly dynamic container
            // must see that `variant` fact instead of fabricating a precise
            // structural requirement from the path spelling.
            for index in 0..self.flows.len() {
                let flow = self.flows[index].clone();
                if let Some(source) = self.producer_hint(flow.source) {
                    let source = match &flow.cases {
                        None => source,
                        Some(cases) => self.project_cases(flow.source, &source, Some(cases))?,
                    };
                    changed |= self.produce(flow.target, source)?;
                }
                if flow.cases.is_none()
                    && let Some(required) = self.consumer_requirement(flow.target)?
                {
                    changed |= self.require(flow.source, required)?;
                }
            }
            for index in 0..self.expressions.len() {
                let (input, expression, expected, cases) = {
                    let rule = &self.expressions[index];
                    (
                        rule.input,
                        rule.expression,
                        rule.expected.clone(),
                        rule.cases.clone(),
                    )
                };
                changed |=
                    self.constrain_expression(input, expression, &expected, cases.as_ref())?;
            }
            for index in 0..self.emissions.len() {
                let (input, output, emission, cases) = {
                    let rule = &self.emissions[index];
                    (rule.input, rule.output, rule.emission, rule.cases.clone())
                };
                let input_type = self
                    .effective_hint(input)?
                    .map(|ty| self.project_cases(input, &ty, cases.as_ref()))
                    .transpose()?;
                let output_type = self.effective_hint(output)?;
                if let Some(ty) = emission_type(
                    emission,
                    input_type.as_ref(),
                    output_type.as_ref(),
                    |required| {
                        if cases.is_none() {
                            self.require(input, required)
                        } else {
                            Ok(false)
                        }
                    },
                )? {
                    changed |= self.produce(output, ty)?;
                }
            }
            if !changed {
                // An open structural requirement is not itself a runtime
                // type. Once all declared and produced bounds have
                // propagated, an otherwise-unanchored source can infer the
                // smallest closed type that satisfies what its consumers
                // actually read. Seed that exact type only at the fixed
                // point, then let ordinary flow propagation carry it.
                let mut has_upstream = alloc::vec![false; self.states.len()];
                for flow in &self.flows {
                    has_upstream[flow.target] = true;
                }
                for (index, state) in self.states.iter_mut().enumerate() {
                    if state.declared.is_none()
                        && state.produced.is_none()
                        && !has_upstream[index]
                        && let Some(required) = state.required.as_ref()
                    {
                        state.produced = Some(close_requirement(required)?);
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }
        }

        let mut effective = Vec::with_capacity(self.states.len());
        for index in 0..self.states.len() {
            let Some(ty) = self.effective_type(index)? else {
                return Err(self.unresolved(&self.states[index]));
            };
            effective.push(ty);
        }
        for rule in &self.expressions {
            let input =
                self.project_cases(rule.input, &effective[rule.input], rule.cases.as_ref())?;
            if expression_reads_data(&rule.expression.root) {
                if resolved_expression_type(&rule.expression.root, &input)
                    .filter(|ty| {
                        *ty != DataType::Variant || rule.expression.ty == DataType::Variant
                    })
                    .or_else(|| {
                        (rule.expression.ty != DataType::Variant)
                            .then(|| rule.expression.ty.clone())
                    })
                    .is_some_and(|actual| actual.is_assignable_to(&rule.expected))
                {
                    continue;
                }
                let Some(requirement) =
                    expression_requirement(&rule.expression.root, &rule.expected)
                else {
                    return Err(self.unresolved(&self.states[rule.input]));
                };
                if !satisfies(&input, &requirement) {
                    return Err(self.conflict(rule.input, close_requirement(&requirement)?, input));
                }
            } else if !rule.expression.ty.is_assignable_to(&rule.expected) {
                return Err(self.conflict(
                    rule.input,
                    rule.expected.clone(),
                    rule.expression.ty.clone(),
                ));
            }
        }
        for rule in &self.emissions {
            let projected =
                self.project_cases(rule.input, &effective[rule.input], rule.cases.as_ref())?;
            let input = &projected;
            let output = &effective[rule.output];
            let inferred =
                emission_type(rule.emission, Some(input), Some(output), |requirement| {
                    if satisfies(input, &requirement) {
                        Ok(false)
                    } else {
                        Err(PlanValidationError::ConflictingPortTypes {
                            node: self.states[rule.input]
                                .key
                                .node
                                .map(|slot| self.plan.nodes[slot].path.clone()),
                            port: self.states[rule.input].key.port.clone(),
                            expected: close_requirement(&requirement)?,
                            found: input.clone(),
                        })
                    }
                })?;
            let Some(inferred) = inferred else {
                return Err(self.unresolved(&self.states[rule.output]));
            };
            if !inferred.is_assignable_to(output) {
                return Err(self.conflict(rule.output, output.clone(), inferred));
            }
        }
        // One final directional audit after every bound has settled.
        for flow in &self.flows {
            let narrowed;
            let source = match &flow.cases {
                None => &effective[flow.source],
                Some(cases) => {
                    narrowed =
                        self.project_cases(flow.source, &effective[flow.source], Some(cases))?;
                    &narrowed
                }
            };
            let target = &effective[flow.target];
            if !source.is_assignable_to(target) {
                return Err(self.conflict(flow.target, target.clone(), source.clone()));
            }
        }

        let mut boundary = Vec::new();
        let mut nodes = alloc::vec![Vec::new(); self.plan.nodes.len()];
        for (state, ty) in self.states.into_iter().zip(effective) {
            let resolved = ResolvedPort {
                port: state.key.port,
                direction: state.direction,
                ty,
                annotations: state.annotations,
                origin: if state.declared.is_some() {
                    TypeOrigin::Declared
                } else {
                    TypeOrigin::Inferred
                },
            };
            match state.key.node {
                Some(node) => nodes[node].push(resolved),
                None => boundary.push(resolved),
            }
        }
        crate::sort::by(&mut boundary, |a, b| {
            (a.port(), a.direction()).cmp(&(b.port(), b.direction()))
        });
        for row in &mut nodes {
            crate::sort::by(row, |a, b| {
                (a.port(), a.direction()).cmp(&(b.port(), b.direction()))
            });
        }
        Ok(ResolvedPortTable { boundary, nodes })
    }

    fn produce(&mut self, index: usize, candidate: DataType) -> Result<bool, PlanValidationError> {
        candidate
            .check_bounds()
            .map_err(|reason| PlanValidationError::InvalidDataType {
                location: self.location(index),
                reason,
            })?;
        if let Some(declared) = self.states[index].declared.as_ref()
            && !candidate.is_assignable_to(declared)
        {
            return Err(self.conflict(index, declared.clone(), candidate));
        }
        if let Some(required) = self.states[index].required.as_ref()
            && !satisfies(&candidate, required)
        {
            return Err(self.conflict(index, close_requirement(required)?, candidate));
        }
        let Some(current) = self.states[index].produced.as_ref() else {
            self.states[index].produced = Some(candidate);
            return Ok(true);
        };
        let joined = join_produced(current, &candidate)
            .map_err(|_| self.conflict(index, current.clone(), candidate))?;
        if &joined == current {
            Ok(false)
        } else {
            self.states[index].produced = Some(joined);
            Ok(true)
        }
    }

    fn require(
        &mut self,
        index: usize,
        candidate: TypeRequirement,
    ) -> Result<bool, PlanValidationError> {
        if let Some(declared) = self.states[index].declared.as_ref()
            && !satisfies(declared, &candidate)
        {
            return Err(self.conflict(index, close_requirement(&candidate)?, declared.clone()));
        }
        if let Some(produced) = self.states[index].produced.as_ref()
            && !satisfies(produced, &candidate)
        {
            return Err(self.conflict(index, close_requirement(&candidate)?, produced.clone()));
        }
        let Some(current) = self.states[index].required.as_ref() else {
            self.states[index].required = Some(candidate);
            return Ok(true);
        };
        let Some(merged) = merge_requirements(current, &candidate) else {
            return Err(self.conflict(
                index,
                close_requirement(current)?,
                close_requirement(&candidate)?,
            ));
        };
        if &merged == current {
            Ok(false)
        } else {
            self.states[index].required = Some(merged);
            Ok(true)
        }
    }

    fn producer_hint(&self, index: usize) -> Option<DataType> {
        self.states[index]
            .declared
            .clone()
            .or_else(|| self.states[index].produced.clone())
    }

    fn consumer_requirement(
        &self,
        index: usize,
    ) -> Result<Option<TypeRequirement>, PlanValidationError> {
        if let Some(declared) = self.states[index].declared.as_ref() {
            return Ok(Some(TypeRequirement::Exact(declared.clone())));
        }
        if let Some(required) = self.states[index].required.as_ref() {
            return Ok(Some(required.clone()));
        }
        Ok(self.states[index]
            .produced
            .as_ref()
            .cloned()
            .map(TypeRequirement::Exact))
    }

    fn effective_hint(&self, index: usize) -> Result<Option<DataType>, PlanValidationError> {
        self.effective_type(index)
    }

    fn effective_type(&self, index: usize) -> Result<Option<DataType>, PlanValidationError> {
        let state = &self.states[index];
        if let Some(declared) = state.declared.as_ref() {
            return Ok(Some(declared.clone()));
        }
        if let Some(produced) = state.produced.as_ref() {
            return Ok(Some(produced.clone()));
        }
        state.required.as_ref().map(close_requirement).transpose()
    }

    fn constrain_expression(
        &mut self,
        input: usize,
        expression: &expr::Tree,
        expected: &DataType,
        cases: Option<&Vec<String>>,
    ) -> Result<bool, PlanValidationError> {
        if !expression_reads_data(&expression.root) {
            if !expression.ty.is_assignable_to(expected) {
                return Err(self.conflict(input, expected.clone(), expression.ty.clone()));
            }
            return Ok(false);
        }
        if let Some(input_type) = self.effective_hint(input)?
            && let Some(actual) = resolved_expression_type(
                &expression.root,
                &self.project_cases(input, &input_type, cases)?,
            )
            .filter(|ty| *ty != DataType::Variant || expression.ty == DataType::Variant)
            .or_else(|| (expression.ty != DataType::Variant).then(|| expression.ty.clone()))
        {
            if actual.is_assignable_to(expected) {
                return Ok(false);
            }
            return Err(self.conflict(input, expected.clone(), actual));
        }
        let Some(required) = expression_requirement(&expression.root, expected) else {
            return Ok(false);
        };
        if cases.is_none() {
            self.require(input, required)
        } else {
            Ok(false)
        }
    }

    fn project_cases(
        &self,
        input: usize,
        ty: &DataType,
        cases: Option<&Vec<String>>,
    ) -> Result<DataType, PlanValidationError> {
        match cases {
            None => Ok(ty.clone()),
            Some(cases)
                if matches!(ty, DataType::StructuralUnion(_))
                    && !cases.is_empty()
                    && expr::tagged_union_for_narrowing(ty).is_some_and(|union| {
                        cases
                            .iter()
                            .all(|name| union.cases().iter().any(|case| case.name() == name))
                    }) =>
            {
                // A case guard does not rewrite a nullable input's carrier.
                // Narrowed reads carry their own checked As; identity flows
                // still need the declared structural-union representation.
                Ok(ty.clone())
            }
            Some(cases) => super::routing::selected_case_type(ty, cases)
                .ok_or_else(|| self.unresolved(&self.states[input])),
        }
    }

    fn location(&self, index: usize) -> String {
        let state = &self.states[index];
        match state.key.node {
            Some(slot) => alloc::format!("{}.{}", self.plan.nodes[slot].path, state.key.port),
            None => alloc::format!("boundary.{}", state.key.port),
        }
    }

    fn conflict(&self, index: usize, expected: DataType, found: DataType) -> PlanValidationError {
        let state = &self.states[index];
        PlanValidationError::ConflictingPortTypes {
            node: state
                .key
                .node
                .map(|slot| self.plan.nodes[slot].path.clone()),
            port: state.key.port.clone(),
            expected,
            found,
        }
    }

    fn unresolved(&self, state: &PortState) -> PlanValidationError {
        PlanValidationError::UnresolvedPortType {
            node: state
                .key
                .node
                .map(|slot| self.plan.nodes[slot].path.clone()),
            port: state.key.port.clone(),
        }
    }
}

pub(super) fn resolve(plan: &ExecutionPlan) -> Result<ResolvedPortTable, PlanValidationError> {
    Solver::new(plan).collect()?.solve()
}

// A branch constrains its own `data`, never the source port shared by its
// siblings. Sets come from closed arms or positive tag tests, not annotations.
fn intersect_cases(left: Option<&Vec<String>>, right: Option<&Vec<String>>) -> Option<Vec<String>> {
    match (left, right) {
        (None, None) => None,
        (Some(cases), None) | (None, Some(cases)) => Some(cases.clone()),
        (Some(left), Some(right)) => Some(
            left.iter()
                .filter(|case| right.contains(case))
                .cloned()
                .collect(),
        ),
    }
}

fn positive_data_cases(expression: &expr::Expr) -> Option<Vec<String>> {
    match expression {
        expr::Expr::Is { expr, target } if matches!(expr.as_ref(), expr::Expr::Path(path) if path.as_slice() == ["data"]) => {
            match target.as_ref() {
                expr::NarrowTarget::Case { name, .. } => Some(alloc::vec![name.clone()]),
                expr::NarrowTarget::Type(_) => None,
            }
        }
        expr::Expr::Binary {
            op: expr::BinaryOp::And,
            left,
            right,
            ..
        } => intersect_cases(
            positive_data_cases(left).as_ref(),
            positive_data_cases(right).as_ref(),
        ),
        _ => None,
    }
}

fn emission_type(
    emission: &EmitValue,
    input: Option<&DataType>,
    expected: Option<&DataType>,
    mut require_input: impl FnMut(TypeRequirement) -> Result<bool, PlanValidationError>,
) -> Result<Option<DataType>, PlanValidationError> {
    match emission {
        EmitValue::Nothing => Ok(None),
        EmitValue::Identity => Ok(input.cloned()),
        EmitValue::Data(tree) => expression_type(tree, input, expected, &mut require_input),
        EmitValue::Patch(fields) => {
            writes_type(fields, input.cloned(), input, expected, &mut require_input)
        }
        EmitValue::FreshData(fields) => {
            let empty = StructType::new(Vec::new())
                .map(DataType::Struct)
                .map_err(|reason| PlanValidationError::InvalidDataType {
                    location: String::from("inferred replacement payload"),
                    reason,
                })?;
            writes_type(fields, Some(empty), input, expected, &mut require_input)
        }
    }
}

pub(super) fn resolved_emission_type(
    emission: &EmitValue,
    input: &DataType,
    expected: &DataType,
) -> Result<Option<DataType>, PlanValidationError> {
    emission_type(emission, Some(input), Some(expected), |_| Ok(false))
}

fn expression_type(
    tree: &expr::Tree,
    input: Option<&DataType>,
    expected: Option<&DataType>,
    require_input: &mut impl FnMut(TypeRequirement) -> Result<bool, PlanValidationError>,
) -> Result<Option<DataType>, PlanValidationError> {
    if matches!(&tree.root, expr::Expr::Path(path) if path.as_slice() == ["data"]) {
        return Ok(input.cloned());
    }
    if expression_reads_data(&tree.root) {
        if let Some(input) = input
            && let Some(resolved) = resolved_expression_type(&tree.root, input)
            && (resolved != DataType::Variant || tree.ty == DataType::Variant)
        {
            // A bare input walk does not carry dispatch facts into record fields.
            // Keep a more specific checked record here; dispatch validation
            // independently re-derives every field under the actual guard.
            if input == &DataType::Variant
                && matches!(tree.root, expr::Expr::Struct(_))
                && tree.ty != resolved
                && tree.ty.is_assignable_to(&resolved)
            {
                return Ok(Some(tree.ty.clone()));
            }
            return Ok(Some(resolved));
        }
        if tree.ty != DataType::Variant {
            return Ok(Some(tree.ty.clone()));
        }
        let Some(expected) = expected else {
            return Ok(None);
        };
        let Some(requirement) = expression_requirement(&tree.root, expected) else {
            return Ok(None);
        };
        require_input(requirement)?;
        return Ok(Some(expected.clone()));
    }
    match &tree.root {
        expr::Expr::List(items) if items.is_empty() => Ok(expected
            .filter(|ty| matches!(ty, DataType::Array(_) | DataType::Variant))
            .cloned()),
        expr::Expr::MapLit(entries) if entries.is_empty() => Ok(expected
            .filter(|ty| matches!(ty, DataType::Map(_) | DataType::Variant))
            .cloned()),
        _ => Ok(intrinsic_expression_type(&tree.root).or_else(|| Some(tree.ty.clone()))),
    }
}

fn writes_type(
    fields: &[crate::plan::FieldWrite],
    mut current: Option<DataType>,
    input: Option<&DataType>,
    expected: Option<&DataType>,
    require_input: &mut impl FnMut(TypeRequirement) -> Result<bool, PlanValidationError>,
) -> Result<Option<DataType>, PlanValidationError> {
    for field in fields {
        let WriteTarget::Data(path) = &field.target else {
            continue;
        };
        let leaf_expected = expected.and_then(|ty| type_at_path(ty, path));
        let Some(leaf) = expression_type(&field.value, input, leaf_expected, require_input)? else {
            return Ok(None);
        };
        if path.is_empty() {
            current = Some(leaf);
        } else {
            current = Some(write_type_path(current, path, leaf)?);
        }
    }
    Ok(current)
}

fn emission_preserves_payload(emission: &EmitValue) -> bool {
    match emission {
        EmitValue::Identity => true,
        EmitValue::Data(tree) => {
            matches!(&tree.root, expr::Expr::Path(path) if path.as_slice() == ["data"])
        }
        EmitValue::Patch(fields) | EmitValue::FreshData(fields) => {
            // Match the runtime's whole-payload witness rule: metadata-only
            // patches preserve data, and a final whole-data `data = data`
            // write makes every earlier payload write dead. This is a type
            // flow, not a spelling-based Variant fallback.
            let mut data_writes = fields
                .iter()
                .filter(|field| matches!(field.target, WriteTarget::Data(_)));
            let Some(last) = data_writes.next_back() else {
                return matches!(emission, EmitValue::Patch(_));
            };
            matches!(&last.target, WriteTarget::Data(path) if path.is_empty())
                && matches!(&last.value.root, expr::Expr::Path(path) if path.as_slice() == ["data"])
        }
        EmitValue::Nothing => false,
    }
}

fn type_at_path<'a>(ty: &'a DataType, path: &[String]) -> Option<&'a DataType> {
    let mut current = ty;
    for segment in path {
        let DataType::Struct(structure) = current else {
            return None;
        };
        current = structure
            .fields()
            .iter()
            .find(|field| field.name() == segment)?
            .ty();
    }
    Some(current)
}

fn requirement_at_path(path: &[String], leaf: TypeRequirement) -> TypeRequirement {
    path.iter().rev().fold(leaf, |nested, segment| {
        TypeRequirement::Struct(BTreeMap::from([(segment.clone(), nested)]))
    })
}

fn close_requirement(requirement: &TypeRequirement) -> Result<DataType, PlanValidationError> {
    match requirement {
        TypeRequirement::Exact(ty) => Ok(ty.clone()),
        TypeRequirement::Struct(fields) => {
            let mut closed = Vec::with_capacity(fields.len());
            for (name, field) in fields {
                closed.push(TypeField::new(name.clone(), close_requirement(field)?));
            }
            StructType::new(closed)
                .map(DataType::Struct)
                .map_err(|reason| PlanValidationError::InvalidDataType {
                    location: String::from("inferred structural constraint"),
                    reason,
                })
        }
    }
}

fn satisfies(ty: &DataType, requirement: &TypeRequirement) -> bool {
    match requirement {
        TypeRequirement::Exact(expected) => ty.is_assignable_to(expected),
        TypeRequirement::Struct(required) => {
            let DataType::Struct(structure) = ty else {
                return false;
            };
            required.iter().all(|(name, requirement)| {
                structure
                    .fields()
                    .iter()
                    .find(|field| field.name() == name)
                    .is_some_and(|field| satisfies(field.ty(), requirement))
            })
        }
    }
}

fn merge_requirements(left: &TypeRequirement, right: &TypeRequirement) -> Option<TypeRequirement> {
    match (left, right) {
        (TypeRequirement::Exact(left), TypeRequirement::Exact(right)) => {
            if left.is_assignable_to(right) {
                Some(TypeRequirement::Exact(left.clone()))
            } else if right.is_assignable_to(left) {
                Some(TypeRequirement::Exact(right.clone()))
            } else {
                None
            }
        }
        (TypeRequirement::Exact(exact), structure @ TypeRequirement::Struct(_))
        | (structure @ TypeRequirement::Struct(_), TypeRequirement::Exact(exact)) => {
            satisfies(exact, structure).then(|| TypeRequirement::Exact(exact.clone()))
        }
        (TypeRequirement::Struct(left), TypeRequirement::Struct(right)) => {
            let mut merged = left.clone();
            for (name, requirement) in right {
                match merged.get(name) {
                    Some(existing) => {
                        merged.insert(name.clone(), merge_requirements(existing, requirement)?);
                    }
                    None => {
                        merged.insert(name.clone(), requirement.clone());
                    }
                }
            }
            Some(TypeRequirement::Struct(merged))
        }
    }
}

fn join_produced(
    left: &DataType,
    right: &DataType,
) -> Result<DataType, crate::datatype::TypeError> {
    if left.is_assignable_to(right) {
        Ok(right.clone())
    } else if right.is_assignable_to(left) {
        Ok(left.clone())
    } else {
        DataType::structural_union(alloc::vec![left.clone(), right.clone()])
    }
}

fn expression_requirement(expr: &expr::Expr, expected: &DataType) -> Option<TypeRequirement> {
    match expr {
        expr::Expr::Path(path) if path.first().is_some_and(|root| root == "data") => Some(
            requirement_at_path(&path[1..], TypeRequirement::Exact(expected.clone())),
        ),
        expr::Expr::Path(_) | expr::Expr::Literal(_) | expr::Expr::Asset(_) => None,
        expr::Expr::Unary { op, expr } => expression_requirement(
            expr,
            match op {
                expr::UnaryOp::Not => &DataType::Bool,
                expr::UnaryOp::Neg => expected,
            },
        ),
        expr::Expr::Binary {
            op, left, right, ..
        } => {
            use expr::BinaryOp::{And, Eq, Ge, Gt, Le, Lt, Ne, Or};
            let (left_expected, right_expected) = match op {
                And | Or => (Some(DataType::Bool), Some(DataType::Bool)),
                Eq | Ne | Lt | Le | Gt | Ge => (
                    intrinsic_expression_type(right),
                    intrinsic_expression_type(left),
                ),
                _ => (Some(expected.clone()), Some(expected.clone())),
            };
            merge_optional_requirements(
                left_expected
                    .as_ref()
                    .and_then(|ty| expression_requirement(left, ty)),
                right_expected
                    .as_ref()
                    .and_then(|ty| expression_requirement(right, ty)),
            )
        }
        expr::Expr::Ternary {
            cond,
            then,
            otherwise,
        } => merge_optional_requirements(
            expression_requirement(cond, &DataType::Bool),
            merge_optional_requirements(
                expression_requirement(then, expected),
                expression_requirement(otherwise, expected),
            ),
        ),
        expr::Expr::Index { base, index } => {
            let collection = match intrinsic_expression_type(index) {
                Some(DataType::String) => DataType::string_map(expected.clone()),
                Some(DataType::Integer(_)) => DataType::array(expected.clone()),
                _ => return None,
            };
            expression_requirement(base, &collection)
        }
        expr::Expr::Call { function, args } => {
            let argument = match function {
                expr::Function::Asset => Some(DataType::String),
                expr::Function::Contains
                | expr::Function::StartsWith
                | expr::Function::EndsWith => {
                    return args.iter().fold(None, |merged, argument| {
                        merge_optional_requirements(
                            merged,
                            expression_requirement(argument, &DataType::String),
                        )
                    });
                }
                expr::Function::Duration | expr::Function::Timestamp | expr::Function::Decimal => {
                    Some(DataType::String)
                }
                expr::Function::Size
                | expr::Function::Has
                | expr::Function::String
                | expr::Function::OptionalMember
                | expr::Function::OptionalIndex
                | expr::Function::OrValue
                | expr::Function::Member => None,
            }?;
            args.first()
                .and_then(|expr| expression_requirement(expr, &argument))
        }
        expr::Expr::List(items) => {
            let DataType::Array(array) = expected else {
                return None;
            };
            items.iter().fold(None, |merged, item| {
                merge_optional_requirements(merged, expression_requirement(item, array.element()))
            })
        }
        expr::Expr::MapLit(entries) => {
            let DataType::Map(map) = expected else {
                return None;
            };
            entries.iter().fold(None, |merged, (_, value)| {
                merge_optional_requirements(merged, expression_requirement(value, map.value()))
            })
        }
        expr::Expr::Struct(fields) => {
            let DataType::Struct(structure) = expected else {
                return None;
            };
            fields.iter().fold(None, |merged, (name, value)| {
                let expected = structure
                    .fields()
                    .iter()
                    .find(|field| field.name() == name)
                    .map(|field| field.ty());
                merge_optional_requirements(
                    merged,
                    expected.and_then(|expected| expression_requirement(value, expected)),
                )
            })
        }
        expr::Expr::Tagged {
            union,
            case,
            fields,
        } => {
            let payload = union
                .cases()
                .iter()
                .find(|candidate| candidate.name() == case)?
                .payload();
            fields.iter().fold(None, |merged, (name, value)| {
                let expected = payload
                    .fields()
                    .iter()
                    .find(|field| field.name() == name)
                    .map(|field| field.ty());
                merge_optional_requirements(
                    merged,
                    expected.and_then(|expected| expression_requirement(value, expected)),
                )
            })
        }
        // Narrowing inspects the input but does not infer that every value on
        // the source port inhabits the tested target.
        expr::Expr::Is { .. } | expr::Expr::As { .. } | expr::Expr::TryAs { .. } => None,
    }
}

fn merge_optional_requirements(
    left: Option<TypeRequirement>,
    right: Option<TypeRequirement>,
) -> Option<TypeRequirement> {
    match (left, right) {
        (Some(left), Some(right)) => merge_requirements(&left, &right),
        (Some(requirement), None) | (None, Some(requirement)) => Some(requirement),
        (None, None) => None,
    }
}

/// Resolves one expression against a known input type. This is deliberately
/// smaller than the expression checker's B3 work: it exists so B2 can tell a
/// real dynamic value from an unsolved variable. Once a path crosses an
/// explicit `variant`, its result remains `variant`; no precise constraint is
/// invented from later field/index spelling. A missing local or state binding,
/// or a `variant` narrowed by Dispatch, needs the complete scope this pass
/// does not carry. Its callers may use the tree's precise result type then;
/// B3 independently verifies that claim, including the narrowing facts,
/// before the plan becomes executable.
pub(super) fn resolved_expression_type(expr: &expr::Expr, input: &DataType) -> Option<DataType> {
    match expr {
        expr::Expr::Path(path) if path.first().is_some_and(|root| root == "data") => {
            let mut current = input.clone();
            for segment in &path[1..] {
                current = match current {
                    DataType::Struct(structure) => structure
                        .fields()
                        .iter()
                        .find(|field| field.name() == segment)?
                        .ty()
                        .clone(),
                    DataType::Map(map) if map.key() == &DataType::String => map.value().clone(),
                    DataType::Variant => DataType::Variant,
                    _ => return None,
                };
            }
            Some(current)
        }
        expr::Expr::Path(_) => intrinsic_expression_type(expr),
        expr::Expr::Literal(value) => intrinsic_value_type(value),
        expr::Expr::Asset(_) => Some(DataType::BYTES),
        expr::Expr::Unary { op, expr } => match op {
            expr::UnaryOp::Not => Some(DataType::Bool),
            expr::UnaryOp::Neg => resolved_expression_type(expr, input),
        },
        expr::Expr::Binary {
            op, left, right, ..
        } => match op {
            expr::BinaryOp::Eq
            | expr::BinaryOp::Ne
            | expr::BinaryOp::Lt
            | expr::BinaryOp::Le
            | expr::BinaryOp::Gt
            | expr::BinaryOp::Ge
            | expr::BinaryOp::And
            | expr::BinaryOp::In
            | expr::BinaryOp::Or => Some(DataType::Bool),
            _ => {
                let left = resolved_expression_type(left, input)?;
                let right = resolved_expression_type(right, input)?;
                join_produced(&left, &right).ok()
            }
        },
        expr::Expr::Ternary {
            then, otherwise, ..
        } => {
            let then = resolved_expression_type(then, input)?;
            let otherwise = resolved_expression_type(otherwise, input)?;
            join_produced(&then, &otherwise).ok()
        }
        expr::Expr::Index { base, .. } => match resolved_expression_type(base, input)? {
            DataType::Array(array) => Some(array.element().clone()),
            DataType::Map(map) => Some(map.value().clone()),
            DataType::Variant => Some(DataType::Variant),
            _ => None,
        },
        expr::Expr::Call { function, args } => Some(match function {
            expr::Function::OptionalIndex
            | expr::Function::OptionalMember
            | expr::Function::OrValue => {
                let [base, key] = args.as_slice() else {
                    return None;
                };
                let base = resolved_expression_type(base, input)?;
                if base == DataType::Variant && !matches!(function, expr::Function::OrValue) {
                    // Dispatch may have proved a map of variant. The full
                    // expression check verifies that proof in its actual arm.
                    return Some(DataType::Variant);
                }
                expr::optional_call_type(
                    function,
                    &base,
                    &resolved_expression_type(key, input)?,
                    key,
                )
                .ok()?
            }
            expr::Function::Member => {
                let [receiver, expr::Expr::Literal(Value::String(name))] = args.as_slice() else {
                    return None;
                };
                expr::member_type(&resolved_expression_type(receiver, input)?, name)?.clone()
            }
            expr::Function::Asset => DataType::BYTES,
            expr::Function::Duration => DataType::DURATION,
            expr::Function::Timestamp => DataType::TIMESTAMP,
            expr::Function::Size => DataType::INT,
            expr::Function::Decimal => DataType::Number,
            expr::Function::Has
            | expr::Function::Contains
            | expr::Function::StartsWith
            | expr::Function::EndsWith => DataType::Bool,
            expr::Function::String => DataType::String,
        }),
        expr::Expr::List(items) => {
            let mut element = None;
            for item in items {
                let item = resolved_expression_type(item, input)?;
                element = Some(match element {
                    Some(current) => join_produced(&current, &item).ok()?,
                    None => item,
                });
            }
            element.map(DataType::array)
        }
        expr::Expr::MapLit(entries) => {
            let mut value = None;
            for (_, item) in entries {
                let item = resolved_expression_type(item, input)?;
                value = Some(match value {
                    Some(current) => join_produced(&current, &item).ok()?,
                    None => item,
                });
            }
            value.map(DataType::string_map)
        }
        expr::Expr::Struct(fields) => {
            let fields = fields
                .iter()
                .map(|(name, value)| {
                    Some(crate::datatype::TypeField::new(
                        name.clone(),
                        resolved_expression_type(value, input)?,
                    ))
                })
                .collect::<Option<alloc::vec::Vec<_>>>()?;
            crate::datatype::StructType::new(fields)
                .ok()
                .map(DataType::Struct)
        }
        expr::Expr::Tagged { union, .. } => Some(DataType::TaggedUnion((**union).clone())),
        expr::Expr::Is { .. } => Some(DataType::Bool),
        expr::Expr::As { target, .. } => Some(narrow_target_type(target)),
        expr::Expr::TryAs { target, .. } => expr::nullable_result(narrow_target_type(target)).ok(),
    }
}

fn intrinsic_expression_type(expr: &expr::Expr) -> Option<DataType> {
    match expr {
        expr::Expr::Literal(value) => intrinsic_value_type(value),
        expr::Expr::Asset(_) => Some(DataType::BYTES),
        expr::Expr::Unary { op, expr } => match op {
            expr::UnaryOp::Not => Some(DataType::Bool),
            expr::UnaryOp::Neg => intrinsic_expression_type(expr),
        },
        expr::Expr::Binary {
            op, left, right, ..
        } => match op {
            expr::BinaryOp::Eq
            | expr::BinaryOp::Ne
            | expr::BinaryOp::Lt
            | expr::BinaryOp::Le
            | expr::BinaryOp::Gt
            | expr::BinaryOp::Ge
            | expr::BinaryOp::And
            | expr::BinaryOp::In
            | expr::BinaryOp::Or => Some(DataType::Bool),
            _ => {
                let left = intrinsic_expression_type(left)?;
                let right = intrinsic_expression_type(right)?;
                join_produced(&left, &right).ok()
            }
        },
        expr::Expr::Call { function, args } => Some(match function {
            expr::Function::OptionalIndex
            | expr::Function::OptionalMember
            | expr::Function::OrValue => {
                let [base, key] = args.as_slice() else {
                    return None;
                };
                expr::optional_call_type(
                    function,
                    &intrinsic_expression_type(base)?,
                    &intrinsic_expression_type(key)?,
                    key,
                )
                .ok()?
            }
            expr::Function::Member => {
                let [receiver, expr::Expr::Literal(Value::String(name))] = args.as_slice() else {
                    return None;
                };
                expr::member_type(&intrinsic_expression_type(receiver)?, name)?.clone()
            }
            expr::Function::Asset => DataType::BYTES,
            expr::Function::Duration => DataType::DURATION,
            expr::Function::Timestamp => DataType::TIMESTAMP,
            expr::Function::Size => DataType::INT,
            expr::Function::Decimal => DataType::Number,
            expr::Function::Has
            | expr::Function::Contains
            | expr::Function::StartsWith
            | expr::Function::EndsWith => DataType::Bool,
            expr::Function::String => DataType::String,
        }),
        expr::Expr::List(items) => {
            let mut element = None;
            for item in items {
                let item = intrinsic_expression_type(item)?;
                element = Some(match element {
                    Some(current) => join_produced(&current, &item).ok()?,
                    None => item,
                });
            }
            Some(DataType::array(element.unwrap_or(DataType::Variant)))
        }
        expr::Expr::MapLit(entries) => {
            let mut value = None;
            for (_, item) in entries {
                let item = intrinsic_expression_type(item)?;
                value = Some(match value {
                    Some(current) => join_produced(&current, &item).ok()?,
                    None => item,
                });
            }
            Some(DataType::string_map(value.unwrap_or(DataType::Variant)))
        }
        expr::Expr::Struct(fields) => {
            let fields = fields
                .iter()
                .map(|(name, value)| {
                    Some(crate::datatype::TypeField::new(
                        name.clone(),
                        intrinsic_expression_type(value)?,
                    ))
                })
                .collect::<Option<alloc::vec::Vec<_>>>()?;
            crate::datatype::StructType::new(fields)
                .ok()
                .map(DataType::Struct)
        }
        expr::Expr::Tagged { union, .. } => Some(DataType::TaggedUnion((**union).clone())),
        expr::Expr::Is { .. } => Some(DataType::Bool),
        expr::Expr::As { target, .. } => Some(narrow_target_type(target)),
        expr::Expr::TryAs { target, .. } => expr::nullable_result(narrow_target_type(target)).ok(),
        expr::Expr::Path(_) | expr::Expr::Ternary { .. } | expr::Expr::Index { .. } => None,
    }
}

fn intrinsic_value_type(value: &crate::value::Value) -> Option<DataType> {
    Some(match value {
        crate::value::Value::Bool(_) => DataType::Bool,
        crate::value::Value::Int(value) => {
            if i32::try_from(*value).is_ok() {
                DataType::INT
            } else {
                DataType::LONG
            }
        }
        crate::value::Value::Uint(value) => DataType::unsigned_literal(*value),
        crate::value::Value::Double(_) => DataType::DOUBLE,
        crate::value::Value::String(_) => DataType::String,
        crate::value::Value::Bytes(_) => DataType::BYTES,
        crate::value::Value::Duration(_) => DataType::DURATION,
        crate::value::Value::Timestamp(_) => DataType::TIMESTAMP,
        // These carriers deliberately omit the surrounding unit, timezone,
        // interval shape or map-key type. A port/schema constraint can recover
        // that information; a context-free expression literal cannot invent
        // it. None of these cases is a context-free source literal.
        crate::value::Value::Uuid(_) => DataType::Uuid,
        crate::value::Value::Date(_)
        | crate::value::Value::Time(_)
        | crate::value::Value::TimestampNtz(_)
        | crate::value::Value::Interval { .. }
        | crate::value::Value::KeyedMap(_) => DataType::Variant,
        crate::value::Value::Null => DataType::Null,
        crate::value::Value::Decimal { .. } => DataType::Number,
        crate::value::Value::Array(items) => {
            let mut element = None;
            for item in items {
                let item = intrinsic_value_type(item)?;
                element = Some(match element {
                    Some(current) => join_produced(&current, &item).ok()?,
                    None => item,
                });
            }
            DataType::array(element.unwrap_or(DataType::Variant))
        }
        crate::value::Value::Map(entries) => {
            let mut item_type = None;
            for item in entries.values() {
                let item = intrinsic_value_type(item)?;
                item_type = Some(match item_type {
                    Some(current) => join_produced(&current, &item).ok()?,
                    None => item,
                });
            }
            DataType::string_map(item_type.unwrap_or(DataType::Variant))
        }
        crate::value::Value::Struct(fields) => {
            let mut resolved = Vec::with_capacity(fields.len());
            for (name, value) in fields {
                resolved.push(TypeField::new(name.clone(), intrinsic_value_type(value)?));
            }
            DataType::Struct(StructType::new(resolved).ok()?)
        }
        crate::value::Value::Enum(_)
        | crate::value::Value::StructuralUnion { .. }
        | crate::value::Value::TaggedUnion(_) => DataType::Variant,
    })
}

fn write_type_path(
    current: Option<DataType>,
    path: &[String],
    leaf: DataType,
) -> Result<DataType, PlanValidationError> {
    let Some((head, rest)) = path.split_first() else {
        return Ok(leaf);
    };
    let mut fields: BTreeMap<String, DataType> = match current {
        Some(DataType::Struct(structure)) => {
            let mut fields = BTreeMap::new();
            for field in structure.fields() {
                fields.insert(field.name().to_string(), field.ty().clone());
            }
            fields
        }
        Some(DataType::Variant) => return Ok(DataType::Variant),
        _ => BTreeMap::new(),
    };
    let nested = write_type_path(fields.remove(head), rest, leaf)?;
    fields.insert(head.clone(), nested);
    let structure = StructType::new(
        fields
            .into_iter()
            .map(|(name, ty)| TypeField::new(name, ty))
            .collect(),
    )
    .map_err(|reason| PlanValidationError::InvalidDataType {
        location: String::from("inferred record payload"),
        reason,
    })?;
    Ok(DataType::Struct(structure))
}

pub(super) fn expression_reads_data(expr: &expr::Expr) -> bool {
    expression_reads_root(expr, "data")
}

/// Whether one checked expression reads a contextual root. This is derived
/// once during plan validation for runtime context such as `now`; it is also
/// the authority used by the data-dependent type solver.
pub(crate) fn expression_reads_root(expr: &expr::Expr, expected: &str) -> bool {
    let mut stack = alloc::vec![expr];
    while let Some(expr) = stack.pop() {
        match expr {
            expr::Expr::Path(path)
                if path.first().is_some_and(|root| root.as_str() == expected) =>
            {
                return true;
            }
            expr::Expr::Path(_) | expr::Expr::Literal(_) | expr::Expr::Asset(_) => {}
            expr::Expr::Unary { expr, .. }
            | expr::Expr::Is { expr, .. }
            | expr::Expr::As { expr, .. }
            | expr::Expr::TryAs { expr, .. } => stack.push(expr),
            expr::Expr::Binary { left, right, .. } => {
                stack.push(left);
                stack.push(right);
            }
            expr::Expr::Ternary {
                cond,
                then,
                otherwise,
            } => {
                stack.push(cond);
                stack.push(then);
                stack.push(otherwise);
            }
            expr::Expr::Index { base, index } => {
                stack.push(base);
                stack.push(index);
            }
            expr::Expr::Call { args, .. } | expr::Expr::List(args) => stack.extend(args),
            expr::Expr::MapLit(entries) => {
                stack.extend(entries.iter().map(|(_, value)| value));
            }
            expr::Expr::Struct(fields) | expr::Expr::Tagged { fields, .. } => {
                stack.extend(fields.iter().map(|(_, value)| value));
            }
        }
    }
    false
}

fn narrow_target_type(target: &expr::NarrowTarget) -> DataType {
    match target {
        expr::NarrowTarget::Type(target) => target.ty().clone(),
        expr::NarrowTarget::Case { payload, .. } => (**payload).clone(),
    }
}
