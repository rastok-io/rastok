//! The source wildcard disappears when dispatch is made exhaustive. Retain just
//! enough to explain it if a simple wire brings a finite Call's terminal here.

use super::*;

pub(super) struct Remainder {
    span: Span,
    named: BTreeSet<String>,
}

impl Remainder {
    pub(super) fn of(source: &SynDispatch, checked: &Dispatch) -> Option<Self> {
        let SynDispatch::Match { arms, .. } = source else {
            return None;
        };
        let span = arms.iter().find_map(|arm| match arm.selector {
            MatchSelector::Fallback(span) => Some(span),
            _ => None,
        })?;
        let mut named = BTreeSet::new();
        match checked {
            Dispatch::ClosedMatch { scrutinee, .. } if is_data(&scrutinee.root) => {
                for arm in arms {
                    if let MatchSelector::Cases(cases) = &arm.selector {
                        named.extend(cases.iter().map(|case| case.text.clone()));
                    }
                }
            }
            Dispatch::OpenMatch { arms, .. } => {
                for arm in arms {
                    named_cases(&arm.predicate.root, &mut named);
                }
            }
            // A closed match on a field or a state cell is not dispatch on the terminal.
            _ => return None,
        }
        Some(Self { span, named })
    }
}

fn is_data(expression: &expr::Expr) -> bool {
    matches!(expression, expr::Expr::Path(path) if matches!(path.as_slice(), [root] if root == "data"))
}

fn named_cases(expression: &expr::Expr, names: &mut BTreeSet<String>) {
    match expression {
        expr::Expr::Is {
            expr: operand,
            target,
        } if is_data(operand) => {
            if let expr::NarrowTarget::Case { name, .. } = &**target {
                names.insert(name.clone());
            }
        }
        expr::Expr::Binary {
            op: expr::BinaryOp::And | expr::BinaryOp::Or,
            left,
            right,
            ..
        } => {
            named_cases(left, names);
            named_cases(right, names);
        }
        _ => {}
    }
}

impl Checker<'_, '_> {
    pub(super) fn check_handler_remainders(&mut self, rule: &RouteRule, graph: &Graph) {
        let RouteSelection::All(destinations) = &rule.selection else {
            return;
        };
        for destination in destinations {
            if let RouteDestination::Port(endpoint) = destination
                && let EndpointOwner::Node(handler) = &endpoint.owner
                && let Some(remainder) = self.handler_remainders.get(endpoint)
                && let Some(diagnostic) =
                    warning(graph, &rule.source, Some(handler), remainder.span, |case| {
                        !remainder.named.contains(case)
                    })
            {
                self.bag.push(diagnostic);
            }
        }
    }
}

pub(super) fn warning(
    graph: &Graph,
    source: &Endpoint,
    handler: Option<&node::Path>,
    span: Span,
    in_remainder: impl Fn(&str) -> bool,
) -> Option<Diagnostic> {
    let EndpointOwner::Node(path) = &source.owner else {
        return None;
    };
    let call = connector_call_semantics(node_at_path(graph, path)?)?;
    if source.port.name() != call.terminal() {
        return None;
    }
    let cases: Vec<_> = call
        .terminal_cases()
        .iter()
        .filter_map(|&(name, visibility)| {
            (visibility == crate::connector::TerminalVisibility::OutcomeUnknown
                && in_remainder(name))
            .then_some(name)
        })
        .collect();
    if cases.is_empty() {
        return None;
    }
    let source = endpoint_display(source);
    let listed = cases.join("`, `");
    let site = match handler {
        Some(owner) => format!("`_` in `{owner}` also receives `{listed}` from `{source}`"),
        None => format!("`_` on `{source}` also receives `{listed}`"),
    };
    Some(
        Diagnostic::new(
            W_MATCH_CATCHALL,
            Phase::Check,
            format!("{site}; the answer may have been lost while the operation succeeded"),
        )
        .with_span(span)
        .with_field("source", source)
        .with_field("owner", handler.unwrap_or(path).to_string())
        .with_field("case", cases.join("|"))
        .with_field(
            "help",
            "name the cases you mean to treat; a named group is not a catch-all",
        ),
    )
}
