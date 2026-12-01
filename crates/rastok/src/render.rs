//! The human face of a diagnostic: rustc-shaped rendering with
//! source lines and underlines, hand-written over the span table.
//!
//! ```text
//! error[E-PORT-UNKNOWN]: this node exposes no port named `zed`
//!   --> probe.rkg:12:8
//!    |
//! 12 |     on zed {
//!    |        ^^^
//!    = port: zed
//! ```
//!
//! The renderer owns presentation only: codes, spans, and fields come
//! from the registry-governed [`Diagnostic`] untouched. Output is
//! plain text, byte-stable for a given input — golden-testable like
//! everything else.

use crate::diagnostics::{Diagnostic, SourceId};
use std::fmt::Write as _;
use unicode_width::UnicodeWidthStr;

mod scenario;
pub(crate) mod value;
pub use scenario::scenario_failures;
pub use value::{render_data, render_port_data};

/// The compiled sources a rendering resolves spans against, in
/// [`SourceId`] order — the same order they were handed to the
/// compiler.
#[derive(Debug, Default)]
pub struct Sources {
    files: Vec<(String, String)>,
}

impl Sources {
    /// An empty source table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds one file; ids are assigned in insertion order.
    pub fn add(&mut self, name: impl Into<String>, text: impl Into<String>) {
        self.files.push((name.into(), text.into()));
    }

    fn get(&self, id: SourceId) -> Option<(&str, &str)> {
        self.files
            .get(id.index() as usize)
            .map(|(name, text)| (name.as_str(), text.as_str()))
    }
}

/// Renders one diagnostic in the rustc shape. A span whose source is
/// unknown degrades to the bare offset form rather than panicking —
/// rendering never fails.
#[must_use]
pub fn render(diagnostic: &Diagnostic, sources: &Sources) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{}[{}]: {}",
        diagnostic.severity(),
        diagnostic.code(),
        diagnostic.message()
    );
    for span in diagnostic.spans() {
        let Some((name, text)) = sources.get(span.source()) else {
            let _ = writeln!(
                out,
                "  --> source#{} @ {}..{}",
                span.source().index(),
                span.range().start,
                span.range().end
            );
            continue;
        };
        let (line_number, line_text, range) = source_line(text, span.range());
        let prefix = &line_text[..range.start];
        let column = prefix.chars().count() + 1;
        let _ = writeln!(out, "  --> {name}:{line_number}:{column}");
        let gutter = line_number.to_string().len();
        let _ = writeln!(out, "{:gutter$} |", "");
        let _ = writeln!(out, "{line_number} | {line_text}");
        let _ = write!(out, "{:gutter$} | ", "");
        mark_columns(&mut out, prefix, ' ');
        let start = out.len();
        mark_columns(&mut out, &line_text[range], '^');
        if !out[start..].contains('^') {
            out.push('^'); // An empty span, including EOF, still has a location.
        }
        out.push('\n');
    }
    // Constructor fields can fail before there are two complete types to name.
    // Preserve the registry fields for tools; the source message names the field.
    let fields = diagnostic.fields();
    let unnamed_structs = diagnostic.code().as_str() == "E-PORT-TYPE"
        && ["expected", "found"]
            .iter()
            .all(|key| fields.iter().any(|(k, v)| k == key && v == "struct"));
    for (name, value) in fields {
        if unnamed_structs && matches!(*name, "expected" | "found") {
            continue;
        }
        let _ = writeln!(out, "  = {name}: {value}");
    }
    out
}

/// Renders a whole bag, one blank line between diagnostics.
#[must_use]
pub fn render_all(diagnostics: &[Diagnostic], sources: &Sources) -> String {
    diagnostics
        .iter()
        .map(|diagnostic| render(diagnostic, sources))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Preserve tabs: the marker and the source then share the terminal's tab stops.
fn mark_columns(out: &mut String, text: &str, marker: char) {
    for (i, run) in text.split('\t').enumerate() {
        if i != 0 {
            out.push('\t');
        }
        out.extend(std::iter::repeat_n(marker, run.width()));
    }
}

/// Return the first source line and a sliceable byte range relative to it.
fn source_line(text: &str, range: std::ops::Range<usize>) -> (usize, &str, std::ops::Range<usize>) {
    let start = text.floor_char_boundary(range.start);
    let line_start = text[..start].rfind('\n').map_or(0, |at| at + 1);
    let number = text[..line_start].matches('\n').count() + 1;
    let line = text[line_start..].split('\n').next().unwrap_or("");
    let end = line.ceil_char_boundary(range.end.saturating_sub(line_start));
    (number, line, start - line_start..end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::compile;
    use crate::connector::contract::ContractCatalog;

    #[test]
    fn a_semantic_refusal_renders_with_its_source_line() {
        // A real semantic rule, not a parser accident: an emission
        // leaving by an input port.
        let source =
            "graph g : App {\n  operator o {\n    on in { in = . }\n  }\n  in -> o -> out\n}\n";
        let Err(bag) = compile(
            &[source],
            &ContractCatalog::try_m0().expect("the standard catalogue holds"),
        ) else {
            panic!("the direction is violated");
        };
        let mut sources = Sources::new();
        sources.add("probe.rkg", source);
        let rendered = render_all(bag.diagnostics(), &sources);
        assert!(
            rendered.contains("error[E-PORT-DIRECTION]"),
            "the code leads: {rendered}"
        );
        assert!(
            rendered.contains("--> probe.rkg:3:"),
            "file, line, column: {rendered}"
        );
        assert!(
            rendered.contains("3 |     on in { in = . }"),
            "the offending line: {rendered}"
        );
        assert!(rendered.contains("^^"), "the underline: {rendered}");
    }

    #[test]
    fn a_shared_diagnostic_counts_characters_in_its_prefix_and_underlined_range() {
        use crate::diagnostics::{Code, Phase, Span};
        let text = "before\n\tété: déjà!\n";
        let start = text.find("déjà").unwrap();
        let span = Span::new(SourceId::new(0), start..start + "déjà".len());
        let diagnostic =
            Diagnostic::new(Code::new("E-EXPR"), Phase::Check, "refused").with_span(span);
        let mut sources = Sources::new();
        sources.add("accent.rkg", text);
        let printed = render(&diagnostic, &sources);
        assert!(printed.contains("accent.rkg:2:7\n"), "{printed}");
        assert!(
            printed.contains("2 | \tété: déjà!\n  | \t     ^^^^\n"),
            "{printed}"
        );
        assert_eq!(diagnostic.spans(), &[span]);
    }

    #[test]
    fn underline_uses_terminal_cells_while_locations_count_source_characters() {
        use crate::diagnostics::{Code, Phase, Span};
        // The prefix and selection vary separately: their width errors must not cancel.
        for (prefix, selected, column, markers) in [
            ("界 ", "x", 3, "   ^"),
            ("x ", "界", 3, "  ^^"),
            ("e\u{301} ", "x", 4, "  ^"),
            ("x ", "e\u{301}", 3, "  ^"),
            ("é\t界", "e\u{301}界", 4, " \t  ^^^"),
            ("👩‍🔬 ", "x", 5, "   ^"),
        ] {
            let line = format!("{prefix}{selected}!");
            let range = prefix.len()..prefix.len() + selected.len();
            let span = Span::new(SourceId::new(0), range);
            let diagnostic =
                Diagnostic::new(Code::new("E-EXPR"), Phase::Check, "refused").with_span(span);
            let mut sources = Sources::new();
            sources.add("unicode.rkg", &line);
            let expected =
                format!("  --> unicode.rkg:1:{column}\n  |\n1 | {line}\n  | {markers}\n");
            let printed = render(&diagnostic, &sources);
            assert!(printed.ends_with(&expected), "{printed}");
            assert_eq!(diagnostic.spans(), &[span]);
        }
    }

    #[test]
    fn membership_underline_starts_under_the_refused_expression_after_an_accent() {
        let line = r#"    on in { out = "été" in data && (1 + 2 in data || false) }"#;
        let source = format!(
            "graph g : App {{ input in: array<string>; output out: bool\n  operator o {{ input in: array<string>; output out: bool\n{line}\n  }}\n  in -> o -> out\n}}"
        );
        let bag = compile(&[&source], &ContractCatalog::try_m0().unwrap()).unwrap_err();
        let mut sources = Sources::new();
        sources.add("probe.rkg", source);
        let printed = render_all(bag.diagnostics(), &sources);
        assert!(printed.contains("error[E-EXPR]: `in`"), "{printed}");
        assert!(printed.contains("--> probe.rkg:3:37\n"), "{printed}");
        let expected = format!("3 | {line}\n  | {}^^^^^^^^^^^^^\n", " ".repeat(36));
        assert!(printed.contains(&expected), "{printed}");
    }

    #[test]
    fn rendering_is_total_even_without_sources() {
        let source =
            "graph g : App {\n  operator o {\n    on in { in = . }\n  }\n  in -> o -> out\n}\n";
        let Err(bag) = compile(
            &[source],
            &ContractCatalog::try_m0().expect("the standard catalogue holds"),
        ) else {
            panic!("the direction is violated");
        };
        let rendered = render_all(bag.diagnostics(), &Sources::new());
        assert!(rendered.contains("source#0"), "degrades, never panics");
    }
}
