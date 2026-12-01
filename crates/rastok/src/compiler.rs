//! Source-to-plan compilation pipeline.
//!
//! Governing rule: [`grammar.md`] — the LL(1) reference grammar. The
//! implementation target it fixes is a hand-written recursive-descent
//! parser with one token of lookahead over a hand-written lexer; Rastok
//! expression spans are delimited here and handed to the expression chain
//! untouched.
//!
//! [`grammar.md`]: https://github.com/rastok-io/rastok/blob/main/docs/spec/grammar.md

pub mod check;
mod constants;
pub mod hir;
mod join_warnings;
mod json_requests;
pub mod lexer;
mod loop_diagnostics;
pub mod lower;
pub mod parser;
mod routing;
pub mod syntax;
mod type_diagnostics;

pub use check::Unit;
pub use hir::Hir;
pub use syntax::SyntaxTree;

use crate::connector::contract;
use crate::diagnostics::{Bag, Code, Diagnostic, Phase, SourceId};
use crate::node;
use crate::plan::{PlanValidationError, SemanticHash, SymbolTable, ValidatedExecutionPlan};

/// The lowering emitted a plan the validator refuses — a compiler
/// defect surfaced through the ordinary error path, never a panic.
pub const E_INTERNAL_PLAN: Code = Code::new("E-INTERNAL-PLAN");

/// The program's plan would serialize deeper than the format
/// reader's budget — a source-level limit, not a compiler defect.
pub const E_PLAN_DEPTH: Code = Code::new("E-PLAN-DEPTH");

/// The result of a successful compilation: a valid plan, its semantic
/// identity, its symbol side table, and the warnings. A plan with
/// errors is unrepresentable — errors return the whole bag instead.
#[derive(Debug, Clone, PartialEq)]
pub struct Compilation {
    /// The executable plan — validated: the lowering's claim that it
    /// produced an executable plan is checked, not assumed.
    pub plan: ValidatedExecutionPlan,
    /// Diagnostic and trace symbols for the plan.
    pub symbols: SymbolTable,
    /// `blake3(canonical HIR)`.
    pub hash: SemanticHash,
    /// Non-fatal diagnostics that accompanied the build.
    pub warnings: Vec<crate::diagnostics::Diagnostic>,
    /// The checked lab corpus — executable by the lab runner, never
    /// identity material.
    pub labs: Vec<hir::Lab>,
    /// Source-faithful Node and Graph definitions for diagnostics and hosted
    /// inspection. This side table never enters the plan or any identity
    /// recipe.
    pub source_definitions: Vec<SourceDefinition>,
    /// Authored scenario text for inspection only, outside plan identity.
    /// Renderers must apply data policy before exposing source literals.
    pub scenario_definitions: Vec<ScenarioDefinition>,
    /// Original source units for physical inspection, never encoded in the plan
    /// or diagnostic recording. Renderers must suppress classified Lab text.
    pub sources: Vec<SourceUnit>,
}

/// Source text retained outside executable identity and recording formats.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceUnit {
    /// Index assigned by the source loader.
    pub index: u32,
    /// Display label; the CLI supplies the authored file name.
    pub name: String,
    /// Exact original text, including comments and trailing newline.
    pub text: String,
    /// Inclusive Lab line ranges, including shared mock declarations.
    pub lab_lines: Vec<(usize, usize)>,
}

/// One authored scenario and its action positions, independent of execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioDefinition {
    /// Checked simulation name.
    pub simulation: String,
    /// Checked scenario name.
    pub scenario: String,
    /// Source table index.
    pub source: SourceId,
    /// One-based first source line.
    pub first_line: usize,
    /// Exact scenario declaration, including comments.
    pub code: String,
    /// One-based lines relative to `code`, in executable action order.
    pub action_lines: Vec<usize>,
    /// Exact assertion and predicate spans, keyed by authored action index.
    /// These source positions never enter executable identity.
    pub expectations: std::collections::BTreeMap<usize, ExpectationSource>,
}

/// Source slices for an assertion report; absent positions are never guessed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectationSource {
    /// The whole authored `expect` statement.
    pub span: crate::diagnostics::Span,
    /// The predicate after `where`, if present.
    pub predicate: Option<crate::diagnostics::Span>,
}

/// One exact source declaration retained beside a successful compilation.
///
/// The validated plan remains the execution authority. This side table only
/// lets physical tools show the code which produced an owner, including its
/// authored attributes, handlers and guards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceDefinition {
    /// Root-relative owner path. The App Graph uses the empty root path.
    pub owner: crate::node::OwnerPath,
    /// Structural declaration kind.
    pub kind: node::Kind,
    /// Source table index handed to [`compile`].
    pub source: SourceId,
    /// First one-based source line covered by the declaration.
    pub first_line: usize,
    /// Last one-based source line covered by the declaration.
    pub last_line: usize,
    /// Exact declaration text, including every handler and guard.
    pub code: String,
    /// Source-only decision locations, never part of the executable plan.
    pub decisions: Vec<(String, Vec<SourceArm>)>,
}

/// One authored decision arm for debugger source highlighting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceArm {
    /// Closed symbolic cases; empty for a predicate or fallback.
    pub cases: Vec<String>,
    /// Exact predicate source, if this is an ordered arm.
    pub predicate: Option<String>,
    /// Whether the author wrote the fallback `_`.
    pub fallback: bool,
    /// Inclusive one-based source lines.
    pub lines: (usize, usize),
    /// Nested decision, if present.
    pub children: Vec<Self>,
}

/// Compiles `.rkg` sources against a contract registry.
///
/// # Errors
///
/// Returns the full diagnostic bag when parsing or checking rejects
/// the unit; no plan exists in that case, by construction.
pub fn compile(sources: &[&str], registry: &contract::ContractCatalog) -> Result<Compilation, Bag> {
    compile_with_assets(sources, registry, None)
}

/// The index of the source DECLARING the `: App` graph, by the
/// parser's own reading — the CLI's asset-root anchor
/// (D-2026-08-10-5). `None` when no source declares one.
#[must_use]
pub fn app_source_index(sources: &[&str], registry: &contract::ContractCatalog) -> Option<usize> {
    use crate::compiler::syntax::TopDecl;
    let mut scratch = Bag::new();
    for (index, source) in sources.iter().enumerate() {
        let source_id = SourceId::new(u32::try_from(index).unwrap_or(u32::MAX));
        let tree = parser::parse(source_id, source, registry, &mut scratch);
        let declares_app = tree.decls.iter().any(|decl| {
            matches!(decl, TopDecl::Graph(graph) if graph
                .annotation
                .as_ref()
                .is_some_and(|annotation| annotation
                    .symbols
                    .iter()
                    .any(|symbol| symbol.text == "App")))
        });
        if declares_app {
            return Some(index);
        }
    }
    None
}

/// [`compile`], with an asset root the `asset(…)` literal may read
/// from at build time (D-2026-08-10-5). `None` refuses every asset.
///
/// # Errors
/// As [`compile`].
pub fn compile_with_assets(
    sources: &[&str],
    registry: &contract::ContractCatalog,
    asset_root: Option<&std::path::Path>,
) -> Result<Compilation, Bag> {
    let mut bag = Bag::new();
    let mut unit = Unit::default();
    for (index, source) in sources.iter().enumerate() {
        let source_id = SourceId::new(u32::try_from(index).unwrap_or(u32::MAX));
        let tree = parser::parse(source_id, source, registry, &mut bag);
        unit.files.push((source_id, tree));
    }
    let hir = check::check(&unit, registry, &mut bag, asset_root);
    let Some(hir) = hir else {
        return Err(bag);
    };
    if bag.has_errors() {
        return Err(bag);
    }
    let source_definitions = source_definitions(&unit, sources);
    let hash = lower::semantic_hash(&hir);
    let (mut plan, symbols) = match lower::lower(&hir) {
        Ok(lowered) => lowered,
        Err(error) => {
            bag.push(
                Diagnostic::new(
                    check::E_CHECK_DEFERRED,
                    Phase::Plan,
                    format!(
                        "`{}` is checked but cannot ship in the current plan format: {}",
                        error.owner, error.detail
                    ),
                )
                .with_field("construct", "categorical plan transport")
                .with_field("owner", error.owner),
            );
            return Err(bag);
        }
    };
    // A Graph proof is derived from the complete unflattened routing. It is
    // evidence beside the plan, never a synthetic application handler.
    for index in 0..plan.nodes.len() {
        let owner = &plan.nodes[index];
        if owner.kind() != crate::node::Kind::Graph {
            continue;
        }
        let Some(proof) = owner.loop_spec().and_then(|spec| spec.proof.as_ref()) else {
            continue;
        };
        let derived = match crate::loop_proof::derive_graph(
            proof.measure.clone(),
            proof.invariant.clone(),
            &plan,
            owner,
        ) {
            Ok(proof) => proof,
            Err(error) => {
                bag.push(
                    Diagnostic::new(
                        check::E_LOOP,
                        Phase::Check,
                        format!(
                            "Loop `{}` cannot be proved to terminate: {error}",
                            owner.path
                        ),
                    )
                    .with_field("owner", owner.path.to_string())
                    .with_field("path", "measure"),
                );
                return Err(bag);
            }
        };
        for extension in &mut plan.nodes[index].extensions {
            if let crate::plan::ExtensionSpec::Loop(spec) = extension {
                spec.proof = Some(derived.clone());
            }
        }
    }
    // Validation also measures growth introduced by lowering. Keep resource
    // refusals distinct from a disagreement with the compiler's type proof.
    let plan = match ValidatedExecutionPlan::try_from_lowered(plan) {
        Ok(plan) => plan,
        // Serialized containment is checked first, independently of the
        // expression budget. Preserve this Plan-phase refusal when both fail.
        Err(PlanValidationError::NestingExceeded {
            depth,
            bound: budget,
        }) => {
            bag.push(
                Diagnostic::new(
                    E_PLAN_DEPTH,
                    Phase::Plan,
                    format!(
                        "the serialized plan reaches level {depth}; the format \
                         requires a level below {budget} (root is level 0)"
                    ),
                )
                .with_field("depth", depth.to_string()),
            );
            return Err(bag);
        }
        Err(PlanValidationError::InvalidDispatch {
            reason:
                crate::plan::DispatchValidationError {
                    kind: crate::plan::DispatchErrorKind::ExpressionDepth { depth },
                    ..
                },
            ..
        }) => {
            bag.push(resolved_expression_depth_diagnostic(depth));
            return Err(bag);
        }
        Err(
            error @ (PlanValidationError::UnresolvedPortType { .. }
            | PlanValidationError::UnwiredOutput { .. }
            | PlanValidationError::ConflictingPortTypes { .. }
            | PlanValidationError::MismatchedEdgePins { .. }
            | PlanValidationError::InvalidInstanceKey { .. }
            | PlanValidationError::ConflictingInstanceKeyTypes { .. }
            | PlanValidationError::UnresolvedInstanceAdmission { .. }
            | PlanValidationError::MissingClosingPolicy { .. }
            | PlanValidationError::AmbiguousJoinMetadataRead { .. }
            | PlanValidationError::AmbiguousInboundCallCorrelation { .. }
            | PlanValidationError::InvalidAnnotationPropagation { .. }
            | PlanValidationError::InvalidLoopControl { .. }
            | PlanValidationError::InvalidRetryPolicy { .. }
            | PlanValidationError::WiringCycle { .. }),
        ) => {
            let explanation = match &error {
                PlanValidationError::InvalidLoopControl { owner, path, .. } => {
                    loop_diagnostics::explain(owner, path, &hir, &unit)
                }
                _ => None,
            };
            let mut diagnostic =
                explanation.unwrap_or_else(|| type_resolution_diagnostic(&error, &hir, &unit));
            if let PlanValidationError::MissingClosingPolicy { owner, .. } = &error
                && let Some(name) = declared_owner(&unit, &hir.app.name, owner)
            {
                diagnostic = diagnostic.with_span(name.name().span);
            }
            bag.push(diagnostic);
            return Err(bag);
        }
        Err(error) => {
            bag.push(internal_plan_diagnostic(&error));
            return Err(bag);
        }
    };
    json_requests::check(&plan, &mut bag);
    json_requests::check_struct_tests(&plan, &hir, sources, &mut bag);
    check_setting_input_casts(&plan, &hir, &mut bag);
    check_app_read_origins(&plan, &hir, &source_definitions, sources, &mut bag);
    if bag.has_errors() {
        return Err(bag);
    }
    join_warnings::check(&plan, &mut bag);
    match plan.loop_repeat_warnings() {
        Ok(warnings) => {
            for warning in warnings {
                let source_owner = plan.nodes[warning.source.node.index()].path.to_string();
                let source = format!("{source_owner}.{}", warning.source.port);
                bag.push(Diagnostic::new(check::W_LOOP_REPEAT, Phase::Check,
                format!("Loop `{}` can repeat visible Call `{}` through `{source} -> Loop.again` without an idempotence guarantee; review the operation or use Retry for a checked repetition policy", warning.owner, warning.connector))
                .with_field("owner", warning.owner.to_string())
                .with_field("source", source)
                .with_field("connector", warning.connector.to_string()));
            }
        }
        Err(error) => {
            bag.push(internal_plan_diagnostic(&error));
            return Err(bag);
        }
    }
    Ok(Compilation {
        plan,
        symbols,
        hash,
        warnings: bag.into_diagnostics(),
        labs: hir.labs,
        source_definitions,
        scenario_definitions: scenario_definitions(&unit, sources),
        sources: unit
            .files
            .iter()
            .zip(sources)
            .map(|((id, tree), text)| SourceUnit {
                index: id.index(),
                name: format!("source-{}.rkg", id.index()),
                text: (*text).to_owned(),
                lab_lines: tree
                    .decls
                    .iter()
                    .filter_map(|decl| match decl {
                        syntax::TopDecl::Lab(lab) => Some(source_lines(text, lab.span)),
                        _ => None,
                    })
                    .collect(),
            })
            .collect(),
    })
}

/// The Contract may accept variant while the actual invocation producers
/// cannot. Use the composed routes and their independently solved port types,
/// never a sample envelope, filter, or destination's requested type.
fn check_setting_input_casts(plan: &ValidatedExecutionPlan, hir: &Hir, bag: &mut Bag) {
    for (owner, target, span) in &hir.input_casts {
        let mut incoming = plan
            .edges()
            .iter()
            .filter(|edge| {
                edge.to.as_ref().is_some_and(|to| {
                    to.port.name() == "in" && plan.nodes[to.node.index()].path == *owner
                })
            })
            .peekable();
        let detail = if incoming.peek().is_none() {
            format!("no producer proves `data as {target}` on `{owner}.in`")
        } else if let Some(edge) = incoming.find(|edge| {
            !plan
                .resolved_ports()
                .endpoint_type(&edge.from)
                .is_some_and(|ty| ty.is_assignable_to(target))
        }) {
            let node = &plan.nodes[edge.from.node.index()];
            let producer = if node.parent.is_none() {
                edge.from.port.to_string()
            } else {
                format!("{}.{}", node.path, edge.from.port)
            };
            format!("producer `{producer}` does not prove `data as {target}` on `{owner}.in`")
        } else {
            continue;
        };
        let message = format!("{detail}; write `as? {target}` or test `is {target}` first");
        bag.push(
            Diagnostic::new(check::E_EXPR, Phase::Check, message.clone())
                .with_span(*span)
                .with_field("detail", message),
        );
    }
}

fn check_app_read_origins(
    plan: &ValidatedExecutionPlan,
    hir: &Hir,
    definitions: &[SourceDefinition],
    sources: &[&str],
    bag: &mut Bag,
) {
    let mut reported = std::collections::BTreeSet::new();
    plan.visit_unwritten_app_reads(|slot, leaf, origin| {
        if !reported.insert((slot, leaf.to_owned(), origin.clone())) {
            return;
        }
        let owner = &plan.nodes[slot.index()].path;
        let from = &plan.nodes[origin.node.index()];
        let origin = if from.parent.is_none() {
            origin.port.to_string()
        } else {
            format!("{}.{}", from.path, origin.port)
        };
        let field = format!("meta.app.{leaf}");
        let detail = format!("`{field}` is read in `{owner}`, but the route from `{origin}` reaches it without writing it; write it on that route, or read `meta.app.?{leaf}`");
        let mut diagnostic = Diagnostic::new(check::E_META_ZONE, Phase::Check, detail)
            .with_field("field", field)
            .with_field("owner", owner.to_string())
            .with_field("origin", origin);
        if let Some(def) = definitions.iter().find(|def| &def.owner == owner) {
            let mut sites = hir.required_app_reads.iter().filter_map(|(name, span)| {
                if name != leaf || span.source() != def.source {
                    return None;
                }
                let source = sources.get(def.source.index() as usize)?;
                let (first, last) = source_lines(source, *span);
                (def.first_line <= first && last <= def.last_line).then_some(*span)
            });
            if let Some(span) = sites.next() && sites.next().is_none() {
                diagnostic = diagnostic.with_span(span);
            }
        }
        bag.push(diagnostic);
    });
}

fn scenario_definitions(unit: &Unit, sources: &[&str]) -> Vec<ScenarioDefinition> {
    let mut definitions = Vec::new();
    for (_, tree) in &unit.files {
        for declaration in &tree.decls {
            let syntax::TopDecl::Lab(lab) = declaration else {
                continue;
            };
            let groups = std::iter::once((&lab.name, &lab.scenarios)).chain(
                lab.simulations
                    .iter()
                    .map(|simulation| (&simulation.name, &simulation.scenarios)),
            );
            for (simulation_name, scenarios) in groups {
                for scenario in scenarios {
                    let span = scenario.span;
                    let Some(source) = sources.get(span.source().index() as usize) else {
                        continue;
                    };
                    let Some(code) = source.get(span.range()) else {
                        continue;
                    };
                    let first_line = source[..span.range().start]
                        .bytes()
                        .filter(|byte| *byte == b'\n')
                        .count()
                        + 1;
                    let action_lines = scenario
                        .body
                        .iter()
                        .filter_map(|item| {
                            let start = match item {
                                syntax::ScenarioItem::Injection { target, .. } => {
                                    target.span.range().start
                                }
                                syntax::ScenarioItem::Advance { span, .. } => span.range().start,
                                syntax::ScenarioItem::Expect(step) => step.span.range().start,
                                syntax::ScenarioItem::Mock(_)
                                | syntax::ScenarioItem::Origin { .. } => return None,
                            };
                            Some(
                                source[span.range().start..start]
                                    .bytes()
                                    .filter(|byte| *byte == b'\n')
                                    .count()
                                    + 1,
                            )
                        })
                        .collect();
                    definitions.push(ScenarioDefinition {
                        simulation: simulation_name.text.clone(),
                        scenario: scenario.name.text.clone(),
                        source: span.source(),
                        first_line,
                        code: code.to_owned(),
                        action_lines,
                        expectations: scenario
                            .body
                            .iter()
                            .filter(|item| {
                                !matches!(
                                    item,
                                    syntax::ScenarioItem::Mock(_)
                                        | syntax::ScenarioItem::Origin { .. }
                                )
                            })
                            .enumerate()
                            .filter_map(|(index, item)| {
                                let syntax::ScenarioItem::Expect(step) = item else {
                                    return None;
                                };
                                Some((
                                    index,
                                    ExpectationSource {
                                        span: step.span,
                                        predicate: match &step.tail {
                                            Some(syntax::ExpectTail::Where(predicate)) => {
                                                Some(predicate.span)
                                            }
                                            None | Some(syntax::ExpectTail::Value(_)) => None,
                                        },
                                    },
                                ))
                            })
                            .collect(),
                    });
                }
            }
        }
    }
    definitions
}

fn source_definitions(unit: &Unit, sources: &[&str]) -> Vec<SourceDefinition> {
    let mut definitions = Vec::new();
    for (_, tree) in &unit.files {
        let Some(app) = tree.decls.iter().find_map(|decl| match decl {
            syntax::TopDecl::Graph(graph)
                if graph.annotation.as_ref().is_some_and(|annotation| {
                    annotation
                        .symbols
                        .first()
                        .is_some_and(|symbol| symbol.text == "App")
                }) =>
            {
                Some(graph)
            }
            _ => None,
        }) else {
            continue;
        };
        collect_graph_definitions(
            app,
            crate::node::OwnerPath::root(),
            sources,
            &mut definitions,
        );
    }
    definitions
}

fn collect_graph_definitions(
    graph: &syntax::GraphDecl,
    path: crate::node::OwnerPath,
    sources: &[&str],
    definitions: &mut Vec<SourceDefinition>,
) {
    push_source_definition(
        definitions,
        path.clone(),
        node::Kind::Graph,
        graph.span,
        sources,
    );
    for item in &graph.body {
        let (name, kind, span) = match item {
            syntax::GraphItem::Operator(decl) => (&decl.name.text, node::Kind::Operator, decl.span),
            syntax::GraphItem::Connector(decl) => {
                (&decl.name.text, node::Kind::Connector, decl.span)
            }
            syntax::GraphItem::Graph(decl) => {
                let Some(child) = child_owner_path(&path, &decl.name.text) else {
                    continue;
                };
                collect_graph_definitions(decl, child, sources, definitions);
                continue;
            }
            syntax::GraphItem::Port(_)
            | syntax::GraphItem::RemovedPartition(_)
            | syntax::GraphItem::Val(_)
            | syntax::GraphItem::Var(_)
            | syntax::GraphItem::Edge(_)
            | syntax::GraphItem::Defaults(_)
            | syntax::GraphItem::Attribute(_)
            | syntax::GraphItem::Handler(_)
            | syntax::GraphItem::Error(_) => continue,
        };
        if let Some(child) = child_owner_path(&path, name) {
            push_source_definition(definitions, child, kind, span, sources);
            if let syntax::GraphItem::Operator(declaration) = item
                && let Some(definition) = definitions.last_mut()
                && let Some(source) = sources.get(span.source().index() as usize)
            {
                definition.decisions = declaration
                    .body
                    .iter()
                    .filter_map(|item| {
                        let syntax::OperatorItem::Handler(handler) = item else {
                            return None;
                        };
                        let trigger = match &handler.trigger {
                            syntax::Trigger::Port(port) => format!("p:{}", port.text),
                            syntax::Trigger::Join(ports) => format!(
                                "join:{}",
                                ports
                                    .iter()
                                    .map(|port| port.text.as_str())
                                    .collect::<Vec<_>>()
                                    .join(",")
                            ),
                            syntax::Trigger::Start(_) => String::from("l:start"),
                            syntax::Trigger::Stop(_) => String::from("l:stop"),
                            _ => return None,
                        };
                        let mut arms = handler
                            .dispatch
                            .as_ref()
                            .map(|dispatch| source_arms(dispatch, source))
                            .unwrap_or_default();
                        if matches!(handler.trigger, syntax::Trigger::Port(_))
                            && let Some(predicate) =
                                handler.guards.iter().find_map(|guard| match guard {
                                    syntax::Guard::Where(expr) => Some(expr),
                                    _ => None,
                                })
                        {
                            arms = vec![
                                SourceArm {
                                    cases: Vec::new(),
                                    predicate: Some(predicate.text.clone()),
                                    fallback: false,
                                    lines: source_lines(source, predicate.span),
                                    children: arms,
                                },
                                SourceArm {
                                    cases: Vec::new(),
                                    predicate: None,
                                    fallback: true,
                                    lines: source_lines(source, predicate.span),
                                    children: Vec::new(),
                                },
                            ];
                        }
                        Some((trigger, arms))
                    })
                    .collect();
            }
        }
    }
}

fn child_owner_path(parent: &crate::node::OwnerPath, name: &str) -> Option<crate::node::OwnerPath> {
    let mut segments = parent.segments().to_vec();
    segments.push(name.to_owned());
    crate::node::OwnerPath::new(segments).ok()
}

fn push_source_definition(
    definitions: &mut Vec<SourceDefinition>,
    owner: crate::node::OwnerPath,
    kind: node::Kind,
    span: crate::diagnostics::Span,
    sources: &[&str],
) {
    let Some(source) = sources.get(span.source().index() as usize) else {
        return;
    };
    let range = span.range();
    let Some(code) = source.get(range.clone()) else {
        return;
    };
    let first_line = source.as_bytes()[..range.start]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
        + 1;
    let final_offset = range.end.saturating_sub(1).max(range.start);
    let last_line = source.as_bytes()[..final_offset]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
        + 1;
    definitions.push(SourceDefinition {
        owner,
        kind,
        source: span.source(),
        first_line,
        last_line,
        code: code.to_owned(),
        decisions: Vec::new(),
    });
}

fn source_lines(source: &str, span: crate::diagnostics::Span) -> (usize, usize) {
    let line = |offset| {
        source.as_bytes()[..offset]
            .iter()
            .filter(|byte| **byte == b'\n')
            .count()
            + 1
    };
    (
        line(span.range().start),
        line(span.range().end.saturating_sub(1).max(span.range().start)),
    )
}

fn source_arms(dispatch: &syntax::Dispatch, source: &str) -> Vec<SourceArm> {
    let syntax::Dispatch::Match { arms, .. } = dispatch else {
        return Vec::new();
    };
    arms.iter()
        .map(|arm| SourceArm {
            cases: match &arm.selector {
                syntax::MatchSelector::Cases(cases) => {
                    cases.iter().map(|case| case.text.clone()).collect()
                }
                _ => Vec::new(),
            },
            predicate: match &arm.selector {
                syntax::MatchSelector::Predicate(expr) => Some(expr.text.clone()),
                _ => None,
            },
            fallback: matches!(arm.selector, syntax::MatchSelector::Fallback(_)),
            lines: source_lines(source, arm.span),
            children: source_arms(&arm.dispatch, source),
        })
        .collect()
}

fn resolved_expression_depth_diagnostic(depth: usize) -> Diagnostic {
    Diagnostic::new(
        E_PLAN_DEPTH,
        Phase::Check,
        format!(
            "the resolved expression reaches depth {depth}, exceeding the expression \
             depth budget of {}; compiler-added conversions count",
            crate::expr::MAX_EXPRESSION_DEPTH
        ),
    )
    .with_field("depth", depth.to_string())
}

enum SourceOwner<'a> {
    Graph(&'a syntax::GraphDecl),
    Node(&'a syntax::Name, &'a [syntax::OperatorItem]),
}

impl<'a> SourceOwner<'a> {
    fn name(&self) -> &'a syntax::Name {
        match self {
            Self::Graph(g) => &g.name,
            Self::Node(name, _) => name,
        }
    }

    fn port(&self, name: &str) -> Option<&'a syntax::PortDecl> {
        match self {
            Self::Graph(g) => g.body.iter().find_map(|i| match i {
                syntax::GraphItem::Port(p) if p.name.text == name => Some(p),
                _ => None,
            }),
            Self::Node(_, body) => body.iter().find_map(|i| match i {
                syntax::OperatorItem::Port(p) if p.name.text == name => Some(p),
                _ => None,
            }),
        }
    }

    fn port_alias(&self, name: &str) -> Option<&'a str> {
        let ty = self.port(name)?.ty.as_ref()?;
        match ty.alternatives.as_slice() {
            [syntax::BaseType::Named(alias)] if !ty.optional => Some(&alias.text),
            _ => None,
        }
    }

    fn at(g: &'a syntax::GraphDecl, path: &str) -> Option<Self> {
        if path.is_empty() {
            return Some(SourceOwner::Graph(g));
        }
        let (first, rest) = path.split_once('.').unwrap_or((path, ""));
        g.body.iter().find_map(|item| match item {
            syntax::GraphItem::Graph(g) if g.name.text == first => Self::at(g, rest),
            syntax::GraphItem::Operator(n) if rest.is_empty() && n.name.text == first => {
                Some(SourceOwner::Node(&n.name, &n.body))
            }
            syntax::GraphItem::Connector(n) if rest.is_empty() && n.name.text == first => {
                Some(SourceOwner::Node(&n.name, &n.body))
            }
            _ => None,
        })
    }
}

fn declared_owner<'a>(unit: &'a Unit, app: &str, path: &str) -> Option<SourceOwner<'a>> {
    unit.files
        .iter()
        .flat_map(|(_, f)| &f.decls)
        .find_map(|d| match d {
            syntax::TopDecl::Graph(g) if g.name.text == app => SourceOwner::at(g, path),
            _ => None,
        })
}

fn type_resolution_diagnostic(error: &PlanValidationError, hir: &Hir, unit: &Unit) -> Diagnostic {
    match error {
        PlanValidationError::UnwiredOutput { node, port } => Diagnostic::new(
            check::E_UNWIRED_OUTPUT,
            Phase::Check,
            format!("`{node}.{port}` can be produced but has no destination; route it or write `{node}.{port} -> nothing`"),
        )
        .with_field("node", node.to_string())
        .with_field("port", port.name()),
        PlanValidationError::UnresolvedPortType { node, port } => Diagnostic::new(
            check::E_PORT_TYPE,
            Phase::Check,
            match node {
                Some(node) => format!(
                    "`{node}.{port}` has no effective payload type; add a type constraint"
                ),
                None => format!(
                    "the boundary port `{port}` has no effective payload type; add a type constraint"
                ),
            },
        )
        .with_field("port", port.name())
        .with_field("expected", "a resolved logical type")
        .with_field("found", "an unsolved inference variable"),
        PlanValidationError::ConflictingPortTypes {
            node,
            port,
            expected,
            found,
        } => {
            let owner = node.as_ref().map(ToString::to_string).unwrap_or_default();
            let declared = declared_owner(unit, &hir.app.name, &owner).and_then(|d| d.port_alias(port.name()));
            let mut names: Vec<_> = hir.named_schemas.iter().map(|(name, schema)| (name.as_str(), schema.ty())).collect();
            if let Some(name) = declared { names.sort_by_key(|(n,_)| *n != name); }
            let difference = type_diagnostics::difference(found, expected, &names);
            let expected = type_diagnostics::describe(expected, &names);
            let found = type_diagnostics::describe(found, &names);
            Diagnostic::new(
            check::E_PORT_TYPE,
            Phase::Check,
            match node {
                Some(node) => format!(
                    "`{node}.{port}` requires `{expected}`, but a producer supplies `{found}`{difference}"
                ),
                None => format!(
                    "the boundary port `{port}` requires `{expected}`, but a producer supplies `{found}`{difference}"
                ),
            },
        )
        .with_field("port", port.name())
        .with_field("expected", expected)
        .with_field("found", found)
        },
        PlanValidationError::MismatchedEdgePins {
            port,
            expected,
            found,
        } => {
            let names: Vec<_> = hir.named_schemas.iter().map(|(name, schema)| (name.as_str(), schema.ty())).collect();
            let difference = type_diagnostics::difference(found, expected, &names);
            let expected = type_diagnostics::describe(expected, &names);
            let found = type_diagnostics::describe(found, &names);
            Diagnostic::new(
            check::E_PORT_TYPE,
            Phase::Check,
            format!(
                "`{port}` requires `{expected}`, but its producer supplies `{found}`{difference}"
            ),
        )
        .with_field("port", port.name())
        .with_field("expected", expected)
        .with_field("found", found)
        },
        PlanValidationError::InvalidInstanceKey { owner, ty } => Diagnostic::new(
            check::E_INSTANCE,
            Phase::Check,
            format!(
                "the instance key on `{owner}` resolves to {ty}; instance keys use canonical scalar/enum leaves or a closed struct of those leaves"
            ),
        )
        .with_field("name", owner)
        .with_field("detail", format!("non-canonical key type {ty}")),
        PlanValidationError::ConflictingInstanceKeyTypes {
            owner,
            expected,
            found,
        } => Diagnostic::new(
            check::E_INSTANCE,
            Phase::Check,
            format!(
                "the instance key on `{owner}` has no single type: it resolves to {expected} and {found} across its inputs"
            ),
        )
        .with_field("name", owner)
        .with_field(
            "detail",
            format!("conflicting key types {expected} and {found}"),
        ),
        PlanValidationError::UnresolvedInstanceAdmission { owner } => Diagnostic::new(
            check::E_INSTANCE,
            Phase::Check,
            format!(
                "the data-dependent instance key on `{owner}` has no resolved admission signature"
            ),
        )
        .with_field("name", owner)
        .with_field("detail", "missing resolved admission signature"),
        PlanValidationError::MissingClosingPolicy { connector, owner } => {
            let owner = if owner.is_empty() { &hir.app.name } else { owner };
            Diagnostic::new(
            check::E_INSTANCE,
            Phase::Check,
            format!(
                "closable owner `{owner}` contains outbound Connector `{connector}` and therefore requires `closing = {{ drain_for = <duration>; settle_for = <duration> }}`"
            ),
        )
        .with_field("name", owner)
        .with_field(
            "detail",
            format!("outbound Connector `{connector}` can remain open during closure"),
        )},
        PlanValidationError::AmbiguousJoinMetadataRead { owner, field } => Diagnostic::new(
            check::E_META_ZONE,
            Phase::Check,
            format!(
                "`{field}` may be absent on `{owner}` after a join; choose one named input with an explicit metadata write before reading it"
            ),
        )
        .with_field("field", field)
        .with_field("detail", "required metadata read after CommonOrAbsent"),
        PlanValidationError::AmbiguousInboundCallCorrelation { node } => Diagnostic::new(
            check::E_CONTRACT_ATTR,
            Phase::Check,
            format!(
                "`{node}` receives a response through a root-mixing join; add `correlate = <direct data or meta path>`"
            ),
        )
        .with_field("node", node.to_string())
        .with_field("attribute", "correlate"),
        PlanValidationError::InvalidAnnotationPropagation { location, reason } => {
            Diagnostic::new(
                check::E_DATA_ANNOTATION,
                Phase::Check,
                format!(
                    "data policy at {location} cannot be derived from every producer: {reason}"
                ),
            )
            .with_field("annotation", "propagation")
            .with_field("path", location)
            .with_field("detail", reason.to_string())
        }
        PlanValidationError::InvalidRetryPolicy { owner, detail } => Diagnostic::new(
            check::E_RETRY, Phase::Check, format!("invalid Retry `{owner}`: {detail}"),
        ).with_field("owner", owner).with_field("detail", detail),
        PlanValidationError::InvalidLoopControl {
            owner,
            path,
            detail,
        } => Diagnostic::new(
            check::E_LOOP_CONTROL,
            Phase::Check,
            format!("cannot prove that Loop `{owner}` always terminates at `{path}`: {detail}"),
        )
        .with_field("owner", owner)
        .with_field("path", path)
        .with_field("detail", *detail),
        PlanValidationError::WiringCycle { node } => Diagnostic::new(
            check::E_GRAPH_CYCLE,
            Phase::Check,
            format!("the wiring cycles through `{node}`; executable edges form a DAG"),
        )
        .with_field("node", node.to_string()),
        _ => internal_plan_diagnostic(error),
    }
}

/// The diagnostic for a lowering/validator disagreement. The payload
/// contract, stable per the registry: code `E-INTERNAL-PLAN`, phase
/// `plan`, field `detail` carrying the violated invariant.
fn internal_plan_diagnostic(error: &PlanValidationError) -> Diagnostic {
    Diagnostic::new(
        E_INTERNAL_PLAN,
        Phase::Plan,
        "the lowering emitted an invalid plan — a compiler bug, please report it",
    )
    .with_field("detail", error.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_port_type_conflict_names_the_written_alias_before_its_structural_twins() {
        use super::*;
        let source = "type Line = struct { id: string }\ntype Out = struct { id: string }\ngraph demo : App { input in: Out; output out: Out; in -> out }";
        let registry = contract::ContractCatalog::try_m0().unwrap();
        let mut bag = Bag::new();
        let id = SourceId::new(0);
        let unit = Unit {
            files: vec![(id, parser::parse(id, source, &registry, &mut bag))],
        };
        let hir = check::check(&unit, &registry, &mut bag, None).unwrap();
        let expected = hir
            .named_schemas
            .iter()
            .find(|(name, _)| name == "Out")
            .unwrap()
            .1
            .ty()
            .clone();
        let error = PlanValidationError::ConflictingPortTypes {
            node: None,
            port: crate::node::Port::new("out").unwrap(),
            expected,
            found: crate::datatype::DataType::Bool,
        };
        let message = type_resolution_diagnostic(&error, &hir, &unit);
        assert!(message.message().contains("`Out`"), "{}", message.message());
    }

    #[test]
    fn scenario_definitions_preserve_authored_dsl_without_affecting_the_plan() {
        let graph = "graph demo : App { input in: int; output out: int; in -> out }";
        let lab = "lab demo {\n simulation test {\n scenario simple {\n // entrée\n app.in = 3\n expect app.out\n }\n }\n}";
        let registry = crate::connector::contract::ContractCatalog::try_m0().expect("catalogue");
        let plain = super::compile(&[graph], &registry).expect("graph");
        let compiled = super::compile(&[graph, lab], &registry).expect("graph and lab");
        assert_eq!(plain.plan, compiled.plan);
        assert_eq!(plain.hash, compiled.hash);
        let definition = &compiled.scenario_definitions[0];
        assert_eq!(definition.simulation, "test");
        assert_eq!(definition.scenario, "simple");
        assert_eq!(definition.source.index(), 1);
        assert_eq!(definition.first_line, 3);
        assert_eq!(definition.action_lines, [3, 4]);
        assert_eq!(
            definition.code,
            "scenario simple {\n // entrée\n app.in = 3\n expect app.out\n }"
        );
    }
    use super::*;

    /// The registered payload: code, phase, and the `detail` field —
    /// what tools and tests key on, per `diagnostics.md` rule 2.
    #[test]
    fn the_internal_plan_diagnostic_carries_its_registered_payload() {
        let error = PlanValidationError::NonCanonicalOrder {
            collection: "nodes",
        };
        let diagnostic = internal_plan_diagnostic(&error);
        assert_eq!(diagnostic.code(), E_INTERNAL_PLAN);
        assert_eq!(diagnostic.code().as_str(), "E-INTERNAL-PLAN");
        assert_eq!(diagnostic.phase(), Phase::Plan);
        assert_eq!(
            diagnostic.fields(),
            [(
                "detail",
                String::from("invalid plan: `nodes` is not in canonical order"),
            )]
        );
    }

    #[test]
    fn successful_compilation_retains_source_faithful_owner_definitions() {
        let source = r#"
graph inspected : App {
  input in: string
  output out: string
  operator relay {
    on in where size(data) > 0 { out = . }
  }

  graph nested {
    input in: string
    output out: string
    operator inner {
      on in { out = . }
    }
    in -> inner -> out
  }

  in -> relay -> nested -> out
}
"#;
        let compilation = compile(
            &[source],
            &crate::connector::contract::ContractCatalog::try_m0()
                .expect("the standard catalogue holds"),
        )
        .expect("the inspection fixture compiles");

        assert_eq!(compilation.source_definitions.len(), 4);
        let app = &compilation.source_definitions[0];
        assert!(app.owner.is_root());
        assert_eq!(app.kind, node::Kind::Graph);
        assert_eq!(app.first_line, 2);
        assert_eq!(app.last_line, 19);
        assert!(app.code.starts_with("graph inspected : App"));

        let relay = &compilation.source_definitions[1];
        assert_eq!(relay.owner.to_string(), "relay");
        assert_eq!(relay.kind, node::Kind::Operator);
        assert_eq!(relay.first_line, 5);
        assert_eq!(relay.last_line, 7);
        assert_eq!(
            relay.code,
            "operator relay {\n    on in where size(data) > 0 { out = . }\n  }"
        );

        let nested = &compilation.source_definitions[2];
        assert_eq!(nested.owner.to_string(), "nested");
        assert_eq!(nested.kind, node::Kind::Graph);
        let inner = &compilation.source_definitions[3];
        assert_eq!(inner.owner.to_string(), "nested.inner");
        assert_eq!(inner.kind, node::Kind::Operator);
        assert!(inner.code.contains("on in { out = . }"));
    }

    #[test]
    fn an_instance_key_uses_the_graphs_resolved_input_type() {
        let source = r#"
graph inferred_instance : App {
  input in: int
  output out: int
  operator relay {
    instance = { key = data }
    lifetime = { kind = persistent }
    on in { out = . }
  }
  in -> relay -> out
}
"#;
        let compilation = compile(
            &[source],
            &crate::connector::contract::ContractCatalog::try_m0()
                .expect("the standard catalogue holds"),
        )
        .expect("the graph supplies the omitted node-port type");
        assert_eq!(
            compilation
                .plan
                .node_instance(crate::node::NodeIndex::new(1))
                .expect("the node has an owner")
                .key
                .as_ref()
                .expect("the node is keyed")
                .ty,
            crate::datatype::DataType::INT
        );
    }

    #[test]
    fn an_idle_process_without_explicit_closing_refuses_at_check() {
        let source = r#"
graph g : App {
  input in: string
  connector shell : Process {
    instance = { key = data }
    lifetime = { kind = idle ; max = duration("1s") }
    command = "cat"
    codec = lines
    idempotent = true
    behavior = deterministic
  }
  in -> shell -> nothing
  shell.err -> nothing
  shell.exit -> nothing
}
"#;
        let bag = compile(
            &[source],
            &crate::connector::contract::ContractCatalog::try_m0()
                .expect("the standard catalogue holds"),
        )
        .expect_err("idle cannot invent a drain or cancellation policy");
        assert!(bag.diagnostics().iter().any(|diagnostic| {
            diagnostic.code() == check::E_INSTANCE
                && diagnostic.message().contains("requires `closing")
        }));
    }

    #[test]
    fn an_inferred_composite_key_closes_after_port_resolution() {
        let source = r#"
graph inferred_composite : App {
  input in: struct { tenant: string, order: long }
  output out: struct { tenant: string, order: long }
  operator relay {
    instance = { key = { payload = data } }
    lifetime = { kind = persistent }
    on in { out = . }
  }
  in -> relay -> out
}
"#;
        let compilation = compile(
            &[source],
            &crate::connector::contract::ContractCatalog::try_m0()
                .expect("the standard catalogue holds"),
        )
        .expect("the resolved input closes every composite-key leaf");
        let key = compilation
            .plan
            .node_instance(crate::node::NodeIndex::new(1))
            .expect("the node has an owner")
            .key
            .as_ref()
            .expect("the node is keyed");
        assert!(key.ty.is_instance_key());
        assert!(matches!(key.ty, crate::datatype::DataType::Struct(_)));
    }

    #[test]
    fn graph_routing_and_finite_lifetimes_share_the_r4_plan() {
        let keyed_graph = r#"
graph keyed_graph : App {
  input in: string
  instance = { key = data }
  lifetime = { kind = persistent }
  operator relay { on in { out = . } }
  in -> relay -> nothing
}
"#;
        compile(
            &[keyed_graph],
            &crate::connector::contract::ContractCatalog::try_m0()
                .expect("the standard catalogue holds"),
        )
        .expect("R3 routes through the Graph-owned key before producer commit");

        let finite = r#"
graph finite_singleton : App {
  input in: string
  operator relay {
    lifetime = { kind = age ; max = duration("30s") }
    on in { out = . }
  }
  in -> relay -> nothing
}
"#;
        let compilation = compile(
            &[finite],
            &crate::connector::contract::ContractCatalog::try_m0()
                .expect("the standard catalogue holds"),
        )
        .expect("R4 executes a fixed owner lifetime");
        assert_eq!(
            compilation
                .plan
                .node_instance(crate::node::NodeIndex::new(1))
                .expect("relay has one owner")
                .lifetime,
            crate::instance::Lifetime::Age(30_000_000_000)
        );
    }

    #[test]
    fn a_resolved_variant_cannot_become_an_instance_key() {
        let source = r#"
graph dynamic_instance : App {
  input in: variant
  output out: variant
  operator relay {
    instance = { key = data }
    lifetime = { kind = persistent }
    on in { out = . }
  }
  in -> relay -> out
}
"#;
        let bag = compile(
            &[source],
            &crate::connector::contract::ContractCatalog::try_m0()
                .expect("the standard catalogue holds"),
        )
        .expect_err("a resolved dynamic value has no canonical instance identity");
        assert!(bag.diagnostics().iter().any(|diagnostic| {
            diagnostic.code() == check::E_INSTANCE
                && diagnostic
                    .message()
                    .contains("canonical scalar/enum leaves")
        }));
    }

    #[test]
    fn one_instance_expression_requires_one_type_across_input_ports() {
        let source = r#"
graph conflicting_instance : App {
  input alpha: int
  input beta: string
  output out: int
  operator relay {
    instance = { key = data }
    lifetime = { kind = persistent }
    input a: int
    input b: string
    output out: int
    on a { out = 1 }
    on b { out = 1 }
  }
  alpha -> relay.a
  beta -> relay.b
  relay -> out
}
"#;
        let bag = compile(
            &[source],
            &crate::connector::contract::ContractCatalog::try_m0()
                .expect("the standard catalogue holds"),
        )
        .expect_err("one key expression cannot change logical type by input port");
        assert!(bag.diagnostics().iter().any(|diagnostic| {
            diagnostic.code() == check::E_INSTANCE
                && diagnostic.message().contains("has no single type")
        }));
    }

    #[test]
    fn loop_fuel_reenters_without_a_spatial_cycle_and_expires_exactly() {
        use crate::connector::exchange::EnvelopeDraft;
        use crate::connector::exchange::IngressProposal;
        use crate::connector::exchange::IngressProvenance;
        use crate::connector::exchange::IngressSequence;
        use crate::envelope::{Data, Namespace};
        use crate::journal::{MemJournal, Record, loop_protocol::Fact};
        use crate::runtime::execution::Execution;
        use crate::value::Value;

        fn run(witness: &str) -> (Execution<'static>, MemJournal) {
            let source = format!(
                r#"
graph app : App {{
  input in: int
  output out: int
  output expired: union {{ LoopExpired {{ last_state: int }} }}
  operator countdown : Loop {{
    input in: int
    output out: int
    output err: union {{ LoopExpired {{ last_state: int }} }}
    {witness}
    on in match {{
      data <= 0 => out = Loop.state.data
      _ => Loop.next = data - 1
    }}
  }}
  in -> countdown -> out
  countdown.err -> expired
}}
"#
            );
            let compilation = compile(
                &[&source],
                &crate::connector::contract::ContractCatalog::try_m0()
                    .expect("the standard catalogue holds"),
            )
            .expect("the finite countdown is a valid Loop");
            let plan = Box::leak(Box::new(compilation.plan));
            let mut journal = MemJournal::new(crate::plan::GraphVersion(1));
            let mut execution = Execution::new(plan, crate::plan::GraphVersion(1));
            execution
                .accept_input(
                    &mut journal,
                    IngressProposal {
                        provenance: IngressProvenance::single(
                            crate::node::Path::new(["loop-test"])
                                .expect("the provenance path is valid"),
                        ),
                        draft: EnvelopeDraft {
                            port: crate::node::Port::new("in").expect("the input port is valid"),
                            data: Data::materialized(Value::Int(3)),
                            ext: Namespace::new(),
                        },
                        sequence: IngressSequence::Next,
                        session: None,
                    },
                )
                .expect("the root is admitted before Loop work");
            execution
                .run_ready(&mut journal)
                .expect("the immediate Loop reaches one terminal fact");
            (execution, journal)
        }

        let (completed, completed_journal) = run("Loop.fuel = 4");
        assert_eq!(completed.outputs().len(), 1);
        assert_eq!(completed.outputs()[0].port.name(), "out");
        assert_eq!(
            crate::runtime::data_value(completed.outputs()[0].envelope.data())
                .expect("the result is materialized"),
            Value::Int(0)
        );
        let completed_facts: Vec<_> = completed_journal
            .records()
            .iter()
            .filter_map(|record| match record {
                Record::Transaction(transaction) => transaction.loop_protocol(),
                _ => None,
            })
            .flat_map(|packet| &packet.facts)
            .collect();
        assert_eq!(
            completed_facts
                .iter()
                .filter(|fact| matches!(fact, Fact::Advanced { .. }))
                .count(),
            3
        );
        assert_eq!(
            completed_facts
                .iter()
                .filter(|fact| matches!(fact, Fact::Admitted { iteration: 1.., .. }))
                .count(),
            3,
            "every selected state crosses the temporal boundary exactly once"
        );
        assert!(matches!(completed_facts.first(), Some(Fact::Opened { .. })));
        assert!(matches!(completed_facts.last(), Some(Fact::Closed { .. })));

        let (expired, expired_journal) = run("Loop.fuel = 2");
        assert_eq!(expired.outputs().len(), 1);
        assert_eq!(expired.outputs()[0].port.name(), "expired");
        let Value::TaggedUnion(expiry) =
            crate::runtime::data_value(expired.outputs()[0].envelope.data())
                .expect("LoopExpired is materialized")
        else {
            panic!("expiry is a tagged union");
        };
        assert_eq!(expiry.case, "LoopExpired");
        assert_eq!(
            expiry.payload,
            vec![(String::from("last_state"), Value::Int(1))]
        );
        assert!(expired_journal.records().iter().any(|record| matches!(
            record,
            Record::Transaction(transaction)
                if transaction.loop_protocol().is_some_and(|packet|
                    packet.facts.iter().any(|fact| matches!(fact, Fact::Expired { .. })))
        )));

        let (proved, proved_journal) = run("Loop.measure = Loop.state.data");
        assert_eq!(proved.outputs().len(), 1);
        assert_eq!(proved.outputs()[0].port.name(), "out");
        assert_eq!(
            crate::runtime::data_value(proved.outputs()[0].envelope.data())
                .expect("the proved result is materialized"),
            Value::Int(0)
        );
        assert_eq!(
            proved_journal
                .records()
                .iter()
                .filter_map(|record| match record {
                    Record::Transaction(transaction) => transaction.loop_protocol(),
                    _ => None,
                })
                .flat_map(|packet| &packet.facts)
                .filter(|fact| matches!(fact, Fact::Admitted { iteration: 1.., .. }))
                .count(),
            3,
            "measure 3 derives exactly four body applications, three of them recurrent"
        );

        let (capped, capped_journal) = run("Loop.fuel = 2\n  Loop.measure = Loop.state.data");
        assert_eq!(
            capped.outputs()[0].port.name(),
            "expired",
            "explicit fuel remains the operational cap when a proof also exists"
        );
        assert!(capped_journal.records().iter().any(|record| matches!(
            record,
            Record::Transaction(transaction)
                if transaction.loop_protocol().is_some_and(|packet|
                    packet.facts.iter().any(|fact| matches!(fact, Fact::Expired { .. })))
        )));
    }

    #[test]
    fn an_open_loop_resumes_from_the_journal_without_regaining_fuel() {
        use crate::connector::exchange::EnvelopeDraft;
        use crate::connector::exchange::IngressProposal;
        use crate::connector::exchange::IngressProvenance;
        use crate::connector::exchange::IngressSequence;
        use crate::envelope::{Data, Namespace};
        use crate::journal::{MemJournal, Record, loop_protocol::Fact};
        use crate::runtime::execution::Execution;
        use crate::value::Value;

        let compilation = compile(
            &[r#"
graph app : App {
  input in: int
  output out: int
  operator countdown : Loop {
    input in: int
    output out: int
    output err: union { LoopExpired { last_state: int } }
    instance = { key = data }
    lifetime = { kind = persistent }
    Loop.fuel = 4
    on in match {
      data <= 0 => out = Loop.state.data
      _ => Loop.next = data - 1
    }
  }
  in -> countdown -> out
  countdown.err -> nothing
}
"#],
            &crate::connector::contract::ContractCatalog::try_m0()
                .expect("the standard catalogue holds"),
        )
        .expect("the finite countdown is a valid Loop");
        let plan = Box::leak(Box::new(compilation.plan));
        let mut journal = MemJournal::new(crate::plan::GraphVersion(1));
        let mut before_crash = Execution::new(plan, crate::plan::GraphVersion(1));
        before_crash
            .accept_input(
                &mut journal,
                IngressProposal {
                    provenance: IngressProvenance::single(
                        crate::node::Path::new(["loop-recovery"])
                            .expect("the provenance path is valid"),
                    ),
                    draft: EnvelopeDraft {
                        port: crate::node::Port::new("in").expect("the input port is valid"),
                        data: Data::materialized(Value::Int(3)),
                        ext: Namespace::new(),
                    },
                    sequence: IngressSequence::Next,
                    session: None,
                },
            )
            .expect("the root is admitted");
        while !journal.records().iter().any(|record| {
            matches!(record,
            Record::Transaction(transaction) if transaction.loop_protocol()
                .is_some_and(|packet| !packet.produced.is_empty()))
        }) {
            assert!(
                before_crash
                    .step(&mut journal)
                    .expect("the first command commits")
            );
        }
        drop(before_crash);

        let mut recovered = Execution::new(plan, crate::plan::GraphVersion(1));
        recovered
            .recover_from_journal(&journal)
            .expect("the open run is reconstructed from journal facts");
        recovered
            .run_ready(&mut journal)
            .expect("the recovered run reaches its original terminal");
        assert_eq!(recovered.outputs().len(), 1);
        assert_eq!(
            crate::runtime::data_value(recovered.outputs()[0].envelope.data())
                .expect("the terminal payload is materialized"),
            Value::Int(0)
        );
        let facts: Vec<_> = journal
            .records()
            .iter()
            .filter_map(|record| match record {
                Record::Transaction(transaction) => transaction.loop_protocol(),
                _ => None,
            })
            .flat_map(|packet| &packet.facts)
            .collect();
        assert_eq!(
            facts
                .iter()
                .filter(|fact| matches!(fact, Fact::Opened { .. }))
                .count(),
            1
        );
        let ordinals: Vec<_> = facts
            .iter()
            .filter_map(|fact| match fact {
                Fact::Advanced { to_iteration, .. } => Some(*to_iteration),
                _ => None,
            })
            .collect();
        assert_eq!(ordinals, [1, 2, 3]);
        assert!(matches!(
            facts.last(),
            Some(Fact::Closed { iteration: 3, .. })
        ));
    }

    #[test]
    fn two_roots_keep_independent_loop_runs_in_one_instance() {
        use crate::connector::exchange::EnvelopeDraft;
        use crate::connector::exchange::IngressProposal;
        use crate::connector::exchange::IngressProvenance;
        use crate::connector::exchange::IngressSequence;
        use crate::envelope::{Data, Namespace};
        use crate::journal::{
            MemJournal, Record,
            loop_protocol::{Fact, LoopView, Phase},
        };
        use crate::runtime::execution::Execution;
        use crate::value::Value;

        let compilation = compile(
            &[r#"
graph app : App {
  input in: int
  output out: int
  operator countdown : Loop {
    input in: int
    output out: int
    output err: union { LoopExpired { last_state: int } }
    Loop.fuel = 3
    on in match {
      data <= 0 => out = Loop.state.data
      _ => Loop.next = data - 1
    }
  }
  in -> countdown -> out
  countdown.err -> nothing
}
"#],
            &crate::connector::contract::ContractCatalog::try_m0()
                .expect("the standard catalogue holds"),
        )
        .expect("the finite countdown is a valid Loop");
        let plan = Box::leak(Box::new(compilation.plan));
        let mut journal = MemJournal::new(crate::plan::GraphVersion(1));
        let mut execution = Execution::new(plan, crate::plan::GraphVersion(1));
        for value in [2, 1] {
            execution
                .accept_input(
                    &mut journal,
                    IngressProposal {
                        provenance: IngressProvenance::single(
                            crate::node::Path::new(["concurrent-loops"])
                                .expect("the provenance path is valid"),
                        ),
                        draft: EnvelopeDraft {
                            port: crate::node::Port::new("in").expect("the input port is valid"),
                            data: Data::materialized(Value::Int(value)),
                            ext: Namespace::new(),
                        },
                        sequence: IngressSequence::Next,
                        session: None,
                    },
                )
                .expect("both roots fit the host mailbox");
        }
        execution
            .run_ready(&mut journal)
            .expect("both runs terminate independently");
        assert_eq!(execution.outputs().len(), 2);
        assert!(execution.outputs().iter().all(|output| {
            crate::runtime::data_value(output.envelope.data()) == Ok(Value::Int(0))
        }));
        let opens: Vec<_> = journal
            .records()
            .iter()
            .filter_map(|record| match record {
                Record::Transaction(transaction) => transaction.loop_protocol(),
                _ => None,
            })
            .flat_map(|packet| &packet.facts)
            .filter_map(|fact| match fact {
                Fact::Opened { run, .. } => Some(*run),
                _ => None,
            })
            .collect();
        assert_eq!(opens.len(), 2);
        assert_ne!(opens[0], opens[1]);
        let fold = LoopView::from_records(journal.records()).expect("both folds are valid");
        assert_eq!(fold.runs().count(), 2);
        for run in opens {
            assert_eq!(
                fold.run(run)
                    .expect("the terminal fold remains queryable")
                    .phase,
                Phase::Closed
            );
        }
    }
}
