//! The source wildcard disappears when dispatch is made exhaustive. Retain just
//! enough to explain it if a simple wire brings a finite Call's terminal here.

use super::*;

pub(super) struct Remainder {
    // Each case can reach several authored wildcards through independent state guards.
    sites: BTreeMap<Span, BTreeSet<String>>,
    other: BTreeSet<Span>,
    known: BTreeSet<String>,
}

impl Remainder {
    pub(super) fn of(
        source: &SynDispatch,
        checked: &Dispatch,
        input: &DataType,
        guard: Option<&expr::Tree>,
    ) -> Option<Self> {
        if !matches!(source, SynDispatch::Match { .. }) {
            return None;
        }
        let known: BTreeSet<_> = match input {
            DataType::TaggedUnion(union) => {
                union.cases().iter().map(|c| c.name().to_owned()).collect()
            }
            _ => BTreeSet::new(),
        };
        let reachable = |case: &str| {
            let mut sites = BTreeSet::new();
            if !guard.is_some_and(|g| case_truth(&g.root, case) == Some(false)) {
                classify(source, checked, case, None, &mut sites);
            }
            sites
        };
        let other = reachable("");
        let mut sites: BTreeMap<_, BTreeSet<_>> =
            other.iter().map(|&s| (s, BTreeSet::new())).collect();
        for case in &known {
            for site in reachable(case) {
                sites.entry(site).or_default().insert(case.clone());
            }
        }
        (!sites.is_empty()).then_some(Self {
            sites,
            other,
            known,
        })
    }
}

fn is_data(expression: &expr::Expr) -> bool {
    matches!(expression, expr::Expr::Path(path) if path.as_slice() == ["data"])
}

/// Fix only the terminal case; runtime state and payload conditions can take either branch.
fn case_truth(e: &expr::Expr, case: &str) -> Option<bool> {
    use expr::{BinaryOp, Expr, NarrowTarget};
    match e {
        Expr::Literal(crate::value::Value::Bool(v)) => Some(*v),
        Expr::Is { expr, target } if is_data(expr) => match &**target {
            NarrowTarget::Case { name, .. } => Some(name == case),
            _ => None,
        },
        Expr::Unary {
            op: expr::UnaryOp::Not,
            expr,
        } => case_truth(expr, case).map(|v| !v),
        Expr::Binary {
            op: op @ (BinaryOp::And | BinaryOp::Or),
            left,
            right,
            ..
        } => {
            let decisive = *op == BinaryOp::Or;
            match (case_truth(left, case), case_truth(right, case)) {
                (Some(a), _) if a == decisive => Some(a),
                (_, Some(b)) if b == decisive => Some(b),
                (Some(_), Some(_)) => Some(!decisive),
                _ => None,
            }
        }
        _ => None,
    }
}

fn classify(
    source: &SynDispatch,
    checked: &Dispatch,
    case: &str,
    wildcard: Option<Span>,
    sites: &mut BTreeSet<Span>,
) {
    match (source, checked) {
        (SynDispatch::Linear { statements, .. }, _) => {
            if let Some(span) = wildcard
                && statements.iter().any(|s| match s {
                    SynStatement::Assign { value, .. } => !matches!(value, SynValue::Nothing(_)),
                    SynStatement::MultiEmit { values, .. } => {
                        values.iter().any(|v| !matches!(v, SynValue::Nothing(_)))
                    }
                    _ => false,
                })
            {
                sites.insert(span);
            }
        }
        (
            SynDispatch::Match { arms, .. },
            Dispatch::OpenMatch {
                arms: predicates,
                fallback,
                ..
            },
        ) => {
            let mut predicates = predicates.iter();
            for arm in arms {
                match &arm.selector {
                    MatchSelector::Predicate(_) => {
                        let Some(predicate) = predicates.next() else {
                            return;
                        };
                        let truth = case_truth(&predicate.predicate.root, case);
                        if truth != Some(false) {
                            // A true predicate can also be true by accident (true, or !Other).
                            // It names this case only if changing the case changes its proof.
                            let named = truth == Some(true)
                                && case_truth(&predicate.predicate.root, "") != Some(true);
                            if !named {
                                classify(&arm.dispatch, &predicate.dispatch, case, wildcard, sites);
                            }
                        }
                        if truth == Some(true) {
                            break;
                        }
                    }
                    MatchSelector::Fallback(span) => {
                        classify(&arm.dispatch, fallback, case, Some(*span), sites)
                    }
                    _ => {}
                }
            }
        }
        (
            SynDispatch::Match { arms, .. },
            Dispatch::ClosedMatch {
                scrutinee,
                arms: branches,
                ..
            },
        ) => {
            for branch in branches {
                let Some(arm) = crate::compiler::syntax::source_closed_arm(arms, &branch.cases)
                else {
                    continue;
                };
                let observed = is_data(&scrutinee.root);
                if observed && !branch.cases.iter().any(|c| c == case) {
                    continue;
                }
                let selected = match &arm.selector {
                    MatchSelector::Fallback(span) => Some(*span),
                    MatchSelector::Cases(_) if observed => continue,
                    _ => wildcard,
                };
                classify(&arm.dispatch, &branch.dispatch, case, selected, sites);
            }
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
            {
                for (&span, named) in &remainder.sites {
                    if let Some(diagnostic) =
                        warning(graph, &rule.source, Some(handler), span, |case| {
                            named.contains(case)
                                || (!remainder.known.contains(case)
                                    && remainder.other.contains(&span))
                        })
                    {
                        self.bag.push(diagnostic);
                    }
                }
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
