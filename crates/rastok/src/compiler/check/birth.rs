//! Source-only reachability at the first delivery. A warning neither changes
//! the checked Dispatch nor adds a close to the executable plan.

use std::collections::BTreeMap;

use super::{W_EMPTY_INSTANCE, expression_reads_path};
use crate::compiler::{hir, syntax};
use crate::diagnostics::{Bag, Diagnostic, Phase, Span};
use crate::expr;
use crate::node::{HandlerActivation, Lifecycle};
use crate::plan::{Dispatch, DispatchStep, EmitValue};
use crate::value::Value;

pub(super) fn check(node: &hir::Node, decl: &syntax::OperatorDecl, bag: &mut Bag) {
    let birth = node
        .vars
        .iter()
        .filter_map(|var| Some((var.name.clone(), var.init.as_ref()?.value.clone())))
        .collect();
    // The caller only supplies successfully checked handlers, still in source
    // order. Only the arms of a *closed* match have been canonicalized.
    let handlers = || {
        node.handlers
            .iter()
            .zip(decl.body.iter().filter_map(|item| match item {
                syntax::OperatorItem::Handler(handler) => Some(handler),
                _ => None,
            }))
    };
    for (handler, source) in handlers() {
        let Some(written) = &source.dispatch else {
            continue;
        };
        let exempt = match handler.activation {
            HandlerActivation::Lifecycle(Lifecycle::Start) => first_leaf(
                &handler.dispatch,
                written,
                written.span(),
                &birth,
                writes_or_stops,
            ),
            // The key alone can make closure observable. By then the cells
            // need not hold their initial values.
            HandlerActivation::Lifecycle(Lifecycle::Stop) => first_leaf(
                &handler.dispatch,
                written,
                written.span(),
                &BTreeMap::new(),
                |steps| {
                    steps
                        .iter()
                        .flat_map(DispatchStep::emissions)
                        .any(|(_, value)| !matches!(value, EmitValue::Nothing))
                },
            ),
            _ => continue,
        };
        if exempt.is_some() {
            return;
        }
    }
    for (handler, source) in handlers() {
        let Some(written) = &source.dispatch else {
            continue;
        };
        let mut dispatch = &handler.dispatch;
        let (trigger, join) = match &handler.activation {
            HandlerActivation::Port(port) => (port.to_string(), false),
            HandlerActivation::Join { ports, .. } => {
                if handler
                    .admission_guard
                    .as_ref()
                    .is_some_and(|t| matches!(birth_value(t, &birth), Some(Value::Bool(false))))
                {
                    continue;
                }
                (
                    format!(
                        "({})",
                        ports
                            .iter()
                            .map(|p| p.name())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    true,
                )
            }
            HandlerActivation::Lifecycle(_) => continue,
        };
        let rejected = if !join
            && let Some(where_span) = source.guards.iter().find_map(|g| match g {
                syntax::Guard::Where(e) => Some(e.span),
                _ => None,
            })
            && let Some((guard, accepted)) = dispatch.filter_parts()
        {
            dispatch = accepted;
            (!matches!(birth_value(guard, &birth), Some(Value::Bool(true)))).then_some(where_span)
        } else {
            None
        };
        if let Some(span) = rejected.or_else(|| {
            first_leaf(dispatch, written, written.span(), &birth, |steps| {
                !writes_or_stops(steps)
            })
        }) {
            let owner = &node.path;
            let message = if join {
                format!("`{owner}` can keep an instance that retains nothing after `on {trigger}`")
            } else {
                format!("`{owner}` can open an instance that retains nothing on `{trigger}`")
            };
            bag.push(
                Diagnostic::new(W_EMPTY_INSTANCE, Phase::Check, message)
                    .with_span(span)
                    .with_field("owner", owner.to_string())
                    .with_field("trigger", trigger)
                    .with_field(
                        "help",
                        "add `stop` to that branch, or use `lifetime = { kind = once }`",
                    ),
            );
        }
    }
}

fn birth_value(tree: &expr::Tree, birth: &BTreeMap<String, Value>) -> Option<Value> {
    // Test the read set before reduction: short-circuiting or has() must not
    // turn a read of the message or an unknown cell into a birth constant.
    if expression_reads_path(&tree.root, |path| {
        path.first().is_none_or(|name| !birth.contains_key(name))
    }) {
        return None;
    }
    expr::const_eval(tree, birth).ok()
}

fn writes_or_stops(steps: &[DispatchStep]) -> bool {
    steps
        .iter()
        .any(|step| matches!(step, DispatchStep::SetVar { .. } | DispatchStep::Stop))
}

fn first_leaf(
    typed: &Dispatch,
    source: &syntax::Dispatch,
    span: Span,
    birth: &BTreeMap<String, Value>,
    accepts: fn(&[DispatchStep]) -> bool,
) -> Option<Span> {
    if let Dispatch::Linear(steps) = typed {
        return accepts(steps).then_some(span);
    }
    let syntax::Dispatch::Match { arms: written, .. } = source else {
        return None;
    };
    let descend = |branch: &Dispatch, arm: &syntax::MatchArm| {
        first_leaf(branch, &arm.dispatch, arm.span, birth, accepts)
    };
    match typed {
        Dispatch::OpenMatch { arms, fallback, .. } => {
            for (arm, written) in arms.iter().zip(written) {
                let decided = birth_value(&arm.predicate, birth);
                if decided != Some(Value::Bool(false)) {
                    let found = descend(&arm.dispatch, written);
                    if found.is_some() || decided == Some(Value::Bool(true)) {
                        return found;
                    }
                }
            }
            descend(fallback, written.last()?)
        }
        Dispatch::ClosedMatch {
            scrutinee, arms, ..
        } => {
            let value = birth_value(scrutinee, birth);
            let case = match &value {
                Some(Value::Bool(true)) => Some("true"),
                Some(Value::Bool(false)) => Some("false"),
                Some(Value::Enum(name)) => Some(name.as_str()),
                Some(Value::TaggedUnion(tagged)) => Some(tagged.case.as_str()),
                _ => None,
            };
            arms.iter()
                .filter(|arm| case.is_none_or(|c| arm.cases.iter().any(|name| name == c)))
                .filter_map(|arm| {
                    descend(
                        &arm.dispatch,
                        syntax::source_closed_arm(written, &arm.cases)?,
                    )
                })
                .min_by_key(|s| s.range().start)
        }
        Dispatch::Linear(_) => None,
    }
}
