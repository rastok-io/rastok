//! Public Markdown and the editor grammar are data contracts, checked without Node.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic
)]

use serde::Deserialize;
use std::path::{Component, Path, PathBuf};

#[path = "site/cli.rs"]
mod published_cli;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    title: String,
    description: String,
    order: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Gallery {
    title: String,
    description: String,
    order: u32,
    teaches: String,
    graph: String,
    golden: String,
    command: String,
    expected: String,
    break_it: String,
    limits: Vec<String>,
}

fn markdown(path: &Path) -> (String, String) {
    let text = std::fs::read_to_string(path).unwrap();
    let (front, body) = text
        .strip_prefix("---\n")
        .expect("front-matter first")
        .split_once("\n---\n")
        .expect("closed front-matter");
    assert!(
        !body.lines().any(|line| line.starts_with("# ")
            || line.starts_with("import ")
            || line.starts_with("export ")),
        "one implicit H1, no MDX: {path:?}"
    );
    (front.into(), body.into())
}

fn reference(path: &str, extension: &str) {
    let relative = Path::new(path);
    assert!(
        relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    );
    assert_eq!(
        relative.extension().and_then(|s| s.to_str()),
        Some(extension)
    );
    let resolved = root()
        .join(relative)
        .canonicalize()
        .expect("referenced artifact exists");
    assert!(
        resolved.starts_with(root().canonicalize().unwrap()),
        "reference stays in the checkout"
    );
}

fn check_documented_labs(page: &str) {
    let (_, body) = markdown(&root().join(page));
    let catalog = rastok::connector::contract::ContractCatalog::try_m0().unwrap();
    let mut programs = 0;
    for block in body.split("```rkg\n").skip(1) {
        let source = block.split_once("\n```").expect("closed program block").0;
        let compilation = rastok::compiler::compile(&[source], &catalog)
            .unwrap_or_else(|diagnostics| panic!("{page}: {diagnostics:?}"));
        let mut scenarios = 0;
        for lab in &compilation.labs {
            for run in rastok::lab::run_program(
                &compilation.plan,
                compilation.hash,
                rastok::plan::GraphVersion(1),
                lab,
                None,
            ) {
                assert!(run.report.passed(), "{page}: {:?}", run.report);
                scenarios += 1;
            }
        }
        assert!(scenarios > 0, "each program demonstrates an executable Lab");
        programs += 1;
    }
    assert!(programs > 0, "{page} contains a complete program");
}

#[test]
fn lab_reference_programs_compile_and_pass_their_scenarios() {
    check_documented_labs("docs/site/reference/lab.md");
}

#[test]
fn migration_examples_compile_and_pass_their_scenarios() {
    check_documented_labs("docs/site/migration.md");
}

#[test]
fn the_httpclient_migration_quotes_the_refusal_for_the_old_mock() {
    let (_, page) = markdown(&root().join("docs/site/migration.md"));
    let source = r#"graph app : App {
      input in: string
      connector peer : HttpClient {
        url = "https://peer.example.test/"
        timeout = duration("1s")
        codec = string; behavior = deterministic
      }
      in -> peer
      peer.out -> nothing
      peer.exit -> nothing
    }
    lab L { mock peer { on in { exit = DecodeFailed {} } } }"#;
    let catalog = rastok::connector::contract::ContractCatalog::try_m0().unwrap();
    let errors = rastok::compiler::compile(&[source], &catalog).expect_err("old mock");
    let [diagnostic] = errors.diagnostics() else {
        panic!("expected just the constructor refusal: {errors:?}");
    };
    assert_eq!(diagnostic.code().as_str(), "E-PORT-TYPE");
    assert!(
        diagnostic
            .message()
            .contains("`DecodeFailed` requires field `message: string`"),
        "{}",
        diagnostic.message()
    );
    let line = format!("error[{}]: {}", diagnostic.code(), diagnostic.message());
    assert!(page.lines().any(|quoted| quoted == line), "{line}");
    let new_case = r#"DecodeFailed { message = "…" }"#;
    assert!(page.lines().any(|row| row.starts_with('|')
        && row.contains("`DecodeFailed {}`")
        && row.contains(new_case)));
    let migrated = source.replace("DecodeFailed {}", new_case);
    rastok::compiler::compile(&[&migrated], &catalog).expect("migrated mock");
}

#[test]
fn public_pages_have_the_site_contract_and_existing_artifacts() {
    for (name, order) in [
        ("index.md", 1),
        ("getting-started.md", 2),
        ("debugger.md", 3),
        ("migration.md", 4),
    ] {
        let (front, _) = markdown(&root().join("docs/site").join(name));
        let page: Page = serde_yaml_ng::from_str(&front).unwrap();
        assert_eq!(page.order, order);
        assert!(
            !page.title.trim().is_empty() && !page.description.trim().is_empty() && page.order > 0
        );
    }
    let mut pages: Vec<_> = std::fs::read_dir(root().join("docs/site/examples"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    pages.sort();
    assert!(!pages.is_empty());
    let mut orders = std::collections::BTreeSet::new();
    for path in pages {
        let (front, body) = markdown(&path);
        let page: Gallery = serde_yaml_ng::from_str(&front).unwrap();
        for value in [
            &page.title,
            &page.description,
            &page.teaches,
            &page.command,
            &page.expected,
            &page.break_it,
        ] {
            assert!(!value.trim().is_empty(), "required field in {path:?}");
        }
        assert!(page.order > 0 && orders.insert(page.order));
        assert!(!page.limits.is_empty() && page.limits.iter().all(|s| !s.trim().is_empty()));
        assert!(page.graph.starts_with("examples/"));
        reference(&page.graph, "rkg");
        reference(&page.golden, "rkc");
        for section in [
            "Run",
            "Read the program",
            "Expected result",
            "Break it",
            "Read the golden difference",
            "Carry forward",
            "Limits",
        ] {
            assert!(
                body.contains(&format!("\n## {section}\n")),
                "{path:?}: {section}"
            );
        }
        assert!(
            !body
                .lines()
                .any(|line| line.starts_with("graph ") && line.trim_end().ends_with('{')),
            "the graph is embedded by reference, not copied"
        );
    }
}

#[test]
fn gallery_chapters_form_a_connected_learning_path() {
    let directory = root().join("docs/site/examples");
    let (_, index) = markdown(&root().join("docs/site/getting-started.md"));
    let index = index
        .split_once("\n## Three ways to learn\n")
        .expect("Getting Started offers the three learning paths")
        .1
        .split_once("\n## How to use the examples\n")
        .expect("the example sequence precedes its reading instructions")
        .0;
    let mut chapters: Vec<_> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let (front, body) = markdown(&path);
            let page: Gallery = serde_yaml_ng::from_str(&front).unwrap();
            (
                page.order,
                path.file_name().unwrap().to_str().unwrap().to_owned(),
                body,
            )
        })
        .collect();
    chapters.sort_by_key(|(order, _, _)| *order);
    assert_eq!(chapters.len(), 8);
    let mut previous_index_position = None;
    for (position, (order, filename, body)) in chapters.iter().enumerate() {
        assert_eq!(
            *order as usize,
            position + 1,
            "no missing published chapter"
        );
        let index_position = index
            .find(&format!("(examples/{filename})"))
            .unwrap_or_else(|| panic!("Getting Started links {filename}"));
        assert!(
            previous_index_position.is_none_or(|previous| previous < index_position),
            "Getting Started presents examples in reading order"
        );
        previous_index_position = Some(index_position);
        let carry = body
            .split_once("\n## Carry forward\n")
            .expect("each chapter leaves the reader with a next step")
            .1
            .split_once("\n## Limits\n")
            .expect("limits remain visible after the learning path")
            .0;
        if let Some((_, previous, _)) = position.checked_sub(1).map(|i| &chapters[i]) {
            assert!(
                carry.contains(&format!("({previous})")),
                "{filename}: previous chapter"
            );
        }
        if let Some((_, next, _)) = chapters.get(position + 1) {
            assert!(
                carry.contains(&format!("({next})")),
                "{filename}: next chapter"
            );
        }
    }
}

#[test]
fn incomplete_or_extended_site_frontmatter_refuses() {
    assert!(serde_yaml_ng::from_str::<Page>("title: A\norder: 1\n").is_err());
    assert!(
        serde_yaml_ng::from_str::<Page>("title: A\ndescription: B\norder: 1\ncomponent: X\n")
            .is_err()
    );
    assert!(
        serde_yaml_ng::from_str::<Page>("title: A\ntitle: C\ndescription: B\norder: 1\n").is_err()
    );
    assert!(serde_yaml_ng::from_str::<Gallery>("title: A\ndescription: B\norder: 1\n").is_err());

    let (front, _) = markdown(&root().join("docs/site/examples/01-echo.md"));
    serde_yaml_ng::from_str::<Gallery>(&front).expect("the current gallery schema is valid");
    let error = serde_yaml_ng::from_str::<Gallery>(&format!("{front}\nreplaces: Example\n"))
        .expect_err("the removed comparison field is not part of the gallery contract");
    assert!(error.to_string().contains("unknown field `replaces`"));
}

#[test]
fn readme_quickstart_is_a_verbatim_copy_of_the_site_source() {
    let block = |path| {
        let text = std::fs::read_to_string(root().join(path)).unwrap();
        text.split_once("<!-- quickstart:start -->")
            .unwrap()
            .1
            .split_once("<!-- quickstart:end -->")
            .unwrap()
            .0
            .to_owned()
    };
    assert_eq!(block("README.md"), block("docs/site/getting-started.md"));
}

#[test]
fn quickstart_installs_the_package_release() {
    let source = std::fs::read_to_string(root().join("docs/site/getting-started.md")).unwrap();
    let quickstart = source
        .split_once("<!-- quickstart:start -->")
        .unwrap()
        .1
        .split_once("<!-- quickstart:end -->")
        .unwrap()
        .0;
    let version = env!("CARGO_PKG_VERSION");
    let releases = "https://github.com/rastok-io/rastok/releases";
    assert!(quickstart.contains(&format!("{releases}/tag/v{version}")));
    for target in ["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"] {
        let archive = format!("rastok-{version}-{target}.tar.gz");
        assert!(quickstart.contains(&format!(
            "curl -fLO {releases}/download/v{version}/{archive} "
        )));
        assert!(quickstart.contains(&format!(
            "curl -fLO {releases}/download/v{version}/{archive}.sha256 "
        )));
        assert!(quickstart.contains(&format!("tar -xzf {archive} rastok")));
    }
    assert!(quickstart.contains(&format!("prints `rastok {version}`")));
    assert!(quickstart.contains(&format!("install rastok --version {version} --locked")));
}

#[test]
fn quickstart_fetches_examples_at_the_installed_release() {
    let source = std::fs::read_to_string(root().join("docs/site/getting-started.md")).unwrap();
    let section = source
        .split_once("### Get the examples")
        .expect("examples after installation")
        .1;
    let section = section.split_once("<!-- quickstart:end -->").unwrap().0;
    assert!(section.contains(&format!(
        "git clone --depth 1 --branch v{} https://github.com/rastok-io/rastok.git rastok-examples\ncd rastok-examples\nrastok simulate examples/echo.rkg",
        env!("CARGO_PKG_VERSION")
    )));
    assert!(section.contains("at the tag of your binary"));
    assert!(section.contains("archive or with `cargo install`"));
}

#[test]
fn guide_chapters_have_a_checked_learning_path() {
    let mut chapters: Vec<_> = std::fs::read_dir(root().join("docs/site/guide"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    chapters.sort();
    assert_eq!(chapters.len(), 10);
    let mut orders = std::collections::BTreeSet::new();
    for (index, path) in chapters.iter().enumerate() {
        let (front, body) = markdown(path);
        let page: Page = serde_yaml_ng::from_str(&front).unwrap();
        assert!(!page.title.trim().is_empty() && !page.description.trim().is_empty());
        assert!(orders.insert(page.order), "duplicate guide order");
        assert_eq!(page.order as usize, index + 1);
        assert!(body.trim_start().starts_with("After this chapter you can"));
        assert!(
            (500..=900).contains(&body.split_whitespace().count()),
            "{path:?}"
        );
        assert!(body.contains("\n## Summary\n"));
        let next = body
            .split_once("\n## Next\n")
            .expect("a next reading step")
            .1;
        assert!(next.contains("(../examples/"), "{path:?}: hands-on mirror");
        if let Some(following) = chapters.get(index + 1) {
            assert!(next.contains(&format!(
                "({})",
                following.file_name().unwrap().to_str().unwrap()
            )));
        }
        assert!(body.contains("../index.md#what-is-available-today"));
        assert!(body.matches("```mermaid\n").count() <= 1);
    }
}

#[test]
fn reference_pages_have_the_simple_ordered_contract() {
    let directory = root().join("docs/site/reference");
    assert_eq!(
        std::fs::read_dir(&directory)
            .unwrap()
            .filter(|entry| entry
                .as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|ext| ext == "md"))
            .count(),
        8
    );
    let mut orders = std::collections::BTreeSet::new();
    for (index, filename) in [
        "authoring-rules.md",
        "types.md",
        "expressions.md",
        "contracts.md",
        "lab.md",
        "diagnostics.md",
        "stdlib.md",
        "execution.md",
    ]
    .iter()
    .enumerate()
    {
        let (front, body) = markdown(&directory.join(filename));
        let page: Page = serde_yaml_ng::from_str(&front).unwrap();
        assert!(!page.title.trim().is_empty() && !page.description.trim().is_empty());
        assert!(orders.insert(page.order), "duplicate reference order");
        assert_eq!(page.order as usize, index + 1);
        assert!(!body.contains("After this chapter"));
        assert!(body.contains("\n## Specified, not shipped\n"));
    }
    let (_, library) = markdown(&directory.join("stdlib.md"));
    for name in [
        "FileExit",
        "ProcessExit",
        "HttpClientExit",
        "HttpServerExit",
        "WebSocketExit",
    ] {
        assert!(library.contains(&format!("`{name}`")), "{name}");
    }
}

#[test]
fn connector_reference_pages_have_checked_declarations() {
    let directory = root().join("docs/site/reference/connectors");
    assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 6);
    for (index, (slug, node, inbound)) in [
        ("file", "read_file", false),
        ("process", "shell", false),
        ("http-client", "network", false),
        ("http-server", "network", true),
        ("websocket-client", "network", false),
        ("websocket-server", "clients", true),
    ]
    .iter()
    .enumerate()
    {
        let (front, body) = markdown(&directory.join(format!("{slug}.md")));
        let page: Page = serde_yaml_ng::from_str(&front).unwrap();
        assert_eq!(page.order as usize, index + 1);
        for heading in [
            "Declaration",
            "Ports and completion",
            "Exit union",
            "Settings",
            "Qualification inventory",
        ] {
            assert!(
                body.contains(&format!("\n## {heading}\n")),
                "{slug}: {heading}"
            );
        }
        let excerpt = body
            .split_once("```rkg\n")
            .unwrap()
            .1
            .split_once("```")
            .unwrap()
            .0;
        let input = if *inbound {
            String::new()
        } else {
            format!("in -> {node}\n")
        };
        let stderr = if *slug == "process" {
            format!("{node}.err -> nothing\n")
        } else {
            String::new()
        };
        let declaration = if *slug == "file" {
            "input in: string\n"
        } else {
            ""
        };
        let source = format!(
            "graph reference : App {{\n{declaration}{excerpt}\n{input}{node}.out -> out\n{node}.exit -> nothing\n{stderr}}}"
        );
        rastok::compiler::compile(
            &[&source],
            &rastok::connector::contract::ContractCatalog::try_m0().unwrap(),
        )
        .unwrap_or_else(|bag| panic!("{slug}: {bag:#?}"));
    }
}

fn markdown_files(mut pending: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    while let Some(path) = pending.pop() {
        if path.is_dir() {
            pending.extend(
                std::fs::read_dir(path)
                    .unwrap()
                    .map(|entry| entry.unwrap().path()),
            );
        } else if path.extension().is_some_and(|extension| extension == "md") {
            paths.push(path);
        }
    }
    paths.sort();
    paths
}

#[test]
fn reference_and_spec_use_source_type_names() {
    let mut stale = Vec::new();
    for path in markdown_files(vec![
        root().join("docs/site/reference"),
        root().join("docs/spec"),
    ]) {
        if path.ends_with("decisions.md") {
            continue;
        }
        let page = std::fs::read_to_string(&path).unwrap();
        let mut projection = false;
        let mut fenced = false;
        for (index, line) in page.lines().enumerate() {
            if line.starts_with("```") {
                fenced = !fenced;
                continue;
            }
            if fenced {
                continue;
            }
            if line.starts_with('#') {
                projection = (path.ends_with("types.md")
                    && ["### JSON Schema", "### Avro", "### Arrow", "### OpenAPI"]
                        .iter()
                        .any(|heading| line.starts_with(heading)))
                    || (path.ends_with("schema-projections.md")
                        && [
                            "## 2. JSON",
                            "## 3. Apache",
                            "## 4. Apache",
                            "## 5. OpenAPI",
                        ]
                        .iter()
                        .any(|heading| line.starts_with(heading)));
            }
            // A projection's first column speaks the source schema's language.
            let source_types = if projection {
                line.strip_prefix('|')
                    .and_then(|row| row.split_once(" | "))
                    .map_or(line, |(_, result)| result)
            } else {
                line
            };
            let mut spans = source_types.split('`').peekable();
            let mut previous = "";
            while let (Some(before), Some(code)) = (spans.next(), spans.next()) {
                // These are fields of a wire tuple or a byte-length notation,
                // not a Rastok type. Actual reading ports in identity.md are checked.
                let wire = (path.ends_with("identity.md") || path.ends_with("errata.md"))
                    && (code.starts_with('[')
                        || code.contains('‖')
                        || code
                            .strip_prefix("bytes(")
                            .and_then(|n| n.strip_suffix(')'))
                            .is_some_and(|n| n.parse::<u32>().is_ok()));
                let codec = matches!(code, "codec = bytes" | "err_codec = bytes")
                    || matches!(
                        code,
                        "json | string | bytes" | "lines \\| jsonl \\| bytes" | "lines \\| bytes"
                    )
                    || (matches!(previous, "codec" | "err_codec") && before.trim() == "|")
                    || (code == "bytes"
                        && (before.trim_end().ends_with("codec")
                            || spans.peek().is_some_and(|text| {
                                text.starts_with(" codec") || text.starts_with(" connector codec")
                            })));
                let obsolete = code
                    .strip_prefix("bytes → ")
                    .unwrap_or(code)
                    .split('"')
                    .step_by(2)
                    .flat_map(|unquoted| {
                        unquoted
                            .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '.'))
                    })
                    .any(|word| match word {
                        "bytes" => {
                            !(codec
                                || wire
                                || code == "Encoded { encoding, bytes }"
                                || code.starts_with("bytes hex {")
                                || code.starts_with("bytes base64 {"))
                        }
                        "int32" | "int64" | "uint64" | "number" | "media_type" => true,
                        _ => false,
                    });
                if obsolete && !before.trim_end().ends_with(", not") {
                    stale.push(format!("{}:{}: `{code}`", path.display(), index + 1));
                }
                previous = code;
            }
        }
    }
    assert!(
        stale.is_empty(),
        "obsolete source types:\n{}",
        stale.join("\n")
    );
}

#[test]
fn reader_docs_do_not_send_people_to_a_private_checkout() {
    let root = root();
    let mut paths = markdown_files(vec![root.join("docs/site")]);
    paths.extend(
        [
            "README.md",
            "WHITEPAPER.md",
            "ROADMAP.md",
            "docs/spec/README.md",
            "bench/vibe/prompts/v6.md",
        ]
        .map(|name| root.join(name)),
    );
    for path in paths {
        let page = std::fs::read_to_string(&path).unwrap();
        for line in page.lines() {
            assert!(
                !line.contains("/Users/") && !line.contains("/home/"),
                "{path:?}: {line}"
            );
            // Links to this project may use its public repository or its clone URL.
            for rest in line.split("github.com/rastok-io/").skip(1) {
                let repository = rest
                    .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '.' | '-' | '_'))
                    .next()
                    .unwrap();
                assert!(
                    matches!(repository, "rastok" | "rastok.git"),
                    "{path:?}: {line}"
                );
            }
            for (end, _) in line.match_indices("` repository") {
                let name = line[..end].rsplit('`').next().unwrap();
                assert!(
                    !name.starts_with("rastok-"),
                    "{path:?}: link to the public source instead of naming a sibling checkout"
                );
            }
        }
    }
}

#[test]
fn current_reader_docs_use_the_current_language() {
    let mut paths = markdown_files(vec![root().join("docs/site")]);
    paths.extend(
        [
            "README.md",
            "ROADMAP.md",
            "WHITEPAPER.md",
            "docs/spec/README.md",
        ]
        .map(|name| root().join(name)),
    );
    for path in paths {
        if path.ends_with("migration.md") {
            continue;
        }
        let doc = std::fs::read_to_string(&path).unwrap();
        let mut fence = None;
        let mut dsl = String::new();
        for line in doc.lines() {
            if let Some(lang) = line.strip_prefix("```") {
                if fence.take().is_none() {
                    fence = Some(matches!(lang.trim(), "rkg" | "rastok"));
                }
            } else if fence == Some(true) {
                dsl.push_str(line.split("//").next().unwrap());
                dsl.push('\n');
            } else if fence.is_none() {
                for snippet in line.split('`').skip(1).step_by(2) {
                    dsl.push_str(snippet);
                    dsl.push('\n');
                }
            }
        }
        let compact = dsl.split_whitespace().collect::<String>();
        // "text" is also an ordinary field name or wire payload. Inspect type
        // positions, not prose, JSON Schema vocabulary or sample string data.
        for word in ["text", "number", "media_type"] {
            for (i, _) in dsl.match_indices(word) {
                let before = &dsl[..i];
                let after = &dsl[i + word.len()..];
                let prev = before.trim_end();
                let next = after.chars().next();
                if next.is_some_and(|c| c.is_alphanumeric() || c == '_')
                    || before.ends_with(|c: char| c.is_alphanumeric() || c == '_')
                {
                    continue;
                }
                let type_position = prev.ends_with(':')
                    || prev.ends_with('<')
                    || prev.ends_with(" as")
                    || prev.ends_with(" is")
                    || prev.ends_with("type")
                    || after.starts_with('!')
                    || (word == "media_type" && after.starts_with('('));
                assert!(
                    !type_position,
                    "{path:?}: obsolete type or reader near {word}"
                );
            }
        }
        assert!(
            !compact.contains("codec=text"),
            "{path:?}: retired codec setting"
        );
        for tail in compact.split("lifetime={").skip(1) {
            let value = tail.split('}').next().unwrap();
            for old in [
                "kind=fixed",
                "kind=single_pass",
                "kind=tumbling",
                "after=",
                "every=",
            ] {
                assert!(!value.contains(old), "{path:?}: obsolete lifetime {value}");
            }
        }
    }
}

#[test]
fn public_page_links_and_typography_are_valid() {
    let site = root().join("docs/site");
    let paths = markdown_files(
        [
            "index.md",
            "getting-started.md",
            "debugger.md",
            "migration.md",
            "guide",
            "examples",
            "reference",
        ]
        .map(|entry| site.join(entry))
        .to_vec(),
    );
    let checkout = root().canonicalize().unwrap();
    for path in paths {
        let (front, body) = markdown(&path);
        assert!(
            !front.contains('\u{2014}'),
            "{path:?}: no em dash in metadata"
        );
        assert!(!body.contains('\u{2014}'), "{path:?}: no em dash");
        let mut fenced = false;
        for line in body.lines() {
            if line.starts_with("```") {
                fenced = !fenced;
            }
            if fenced {
                continue;
            }
            // Public pages use inline Markdown links; code fences are not links.
            for link in line.split("](").skip(1) {
                let target = link.split_once(')').expect("closed inline link").0;
                if target.starts_with("https://") || target.starts_with("mailto:") {
                    continue;
                }
                let (file, fragment) = target
                    .split_once('#')
                    .map_or((target, None), |(file, fragment)| (file, Some(fragment)));
                let destination = if file.is_empty() {
                    path.clone()
                } else {
                    path.parent().unwrap().join(file)
                };
                let resolved = destination
                    .canonicalize()
                    .unwrap_or_else(|error| panic!("{path:?}: {target}: {error}"));
                assert!(
                    resolved.starts_with(&checkout),
                    "link stays in the checkout"
                );
                if let Some(fragment) = fragment {
                    let source = std::fs::read_to_string(resolved).unwrap();
                    assert!(
                        source
                            .lines()
                            .filter(|line| line.starts_with('#'))
                            .any(|line| {
                                let heading: String = line
                                    .trim_start_matches('#')
                                    .trim()
                                    .to_lowercase()
                                    .chars()
                                    .filter(|ch| {
                                        ch.is_alphanumeric() || ch.is_whitespace() || *ch == '-'
                                    })
                                    .collect();
                                heading.split_whitespace().collect::<Vec<_>>().join("-") == fragment
                            }),
                        "{path:?}: missing heading {target}"
                    );
                }
            }
        }
    }
}

#[test]
fn book_dsl_blocks_are_exact_slices_of_shipped_examples() {
    fn dedent(text: &str) -> String {
        let indent = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| line.len() - line.trim_start().len())
            .min()
            .unwrap_or(0);
        text.lines()
            .map(|line| {
                if line.trim().is_empty() {
                    ""
                } else {
                    &line[indent..]
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
    let examples: Vec<String> = [
        "echo",
        "file-pipeline",
        "webhook-to-partner",
        "sensor-alarm",
        "keyed-retry",
        "countdown",
        "agent-http",
    ]
    .map(|name| std::fs::read_to_string(root().join(format!("examples/{name}.rkg"))).unwrap())
    .into();
    let mut paths = vec![root().join("docs/site/index.md")];
    paths.extend(
        std::fs::read_dir(root().join("docs/site/guide"))
            .unwrap()
            .map(|entry| entry.unwrap().path()),
    );
    for path in paths {
        let (_, body) = markdown(&path);
        let mut count = 0;
        for block in body.split("```rkg\n").skip(1) {
            let excerpt = block.split_once("```").unwrap().0.trim_end_matches('\n');
            let lines = excerpt.lines().count();
            assert!(
                examples.iter().any(|source| source
                    .lines()
                    .collect::<Vec<_>>()
                    .windows(lines)
                    .any(|slice| dedent(&slice.join("\n")) == dedent(excerpt))),
                "{path:?}: the excerpt must be a contiguous source slice, only dedented"
            );
            count += 1;
        }
        // The CLI chapter's syntax is compared with the binary's help in cli.rs.
        if path.file_name().unwrap() != "09-command-line.md" {
            assert!(count > 0, "{path:?}: read the actual program");
        }
    }
}

#[test]
fn current_public_status_matches_the_package_and_contracts() {
    let paper = std::fs::read_to_string(root().join("WHITEPAPER.md")).unwrap();
    let version = rastok_core::plan::FORMAT_VERSION;
    assert!(paper.contains(&format!("Format-{version} (")));
    assert!(paper.contains(&format!("**package {version} / diagnostic recording 1**")));
    assert!(!paper.contains("blessing pending review"));
    let contract = rastok_core::connector::stdlib::PROCESS_CONNECTOR_ID;
    assert!(paper.contains(contract), "whitepaper names {contract}");
    for stale in [
        "process@2",
        "process@3",
        "process@4",
        "process@5",
        "`effect` make repetition safe",
        "effect is `none`",
        "port-type, effect, behavior",
    ] {
        assert!(!paper.contains(stale), "whitepaper still teaches {stale}");
    }

    let catalogue = std::fs::read_to_string(root().join("docs/examples/README.md")).unwrap();
    assert!(catalogue.contains(&format!("**format-{version} / diagnostic-recording-1**")));
    assert!(catalogue.contains("time-carriers-identity.md"));
    assert!(catalogue.contains("connector-rework-identity.md"));
    assert!(catalogue.contains("lifecycle-registry-identity.md"));
    assert!(!catalogue.contains("unblessed v19 candidate"));
    assert!(!catalogue.contains("v18 is the last qualified"));

    let registry = std::fs::read_to_string(root().join("docs/spec/identity.md")).unwrap();
    assert!(registry.contains(&format!("**Format {version}, diagnostic recording 1.**")));
    for path in [
        "docs/spec/execution-model.md",
        "docs/spec/delivery-semantics.md",
        "docs/spec/loop.md",
        "docs/spec/retry.md",
    ] {
        let source = std::fs::read_to_string(root().join(path)).unwrap();
        let status = source
            .lines()
            .find(|line| line.starts_with("> **Status"))
            .unwrap();
        assert!(
            status.contains("[current format](identity.md)"),
            "{path}: {status}"
        );
    }
    for path in [
        "docs/architecture/opening-showcase.md",
        "docs/architecture/diagnostic-recording.md",
    ] {
        let source = std::fs::read_to_string(root().join(path)).unwrap();
        let status = source.split("\n## ").next().unwrap();
        assert!(
            status.contains("[current plan package](../spec/identity.md)"),
            "{path}: the live status must refer to the current registry"
        );
        assert!(status.contains("connector-rework-identity.md"), "{path}");
        assert!(status.contains("lifecycle-registry-identity.md"), "{path}");
    }
}

#[test]
fn live_loop_diagnostics_do_not_reintroduce_retired_codes() {
    let source = std::fs::read_to_string(root().join("docs/spec/loop.md")).unwrap();
    let registry = std::fs::read_to_string(root().join("docs/spec/diagnostics.md")).unwrap();
    let table = source
        .split_once("## 15. Named diagnostics")
        .unwrap()
        .1
        .split_once("## 16.")
        .unwrap()
        .0;
    let mut codes = 0;
    for row in table.lines() {
        let Some(code) = row.split('|').nth(1) else {
            continue;
        };
        let code = code.trim().trim_matches('`');
        if !(code.starts_with("E-") || code.starts_with("W-")) {
            continue;
        }
        let registered = registry
            .lines()
            .find(|line| line.starts_with(&format!("| {code} |")))
            .unwrap_or_else(|| panic!("unregistered Loop diagnostic {code}"));
        assert_ne!(
            registered.split('|').nth(2).unwrap().trim(),
            "retired",
            "loop.md still presents retired {code} as an active diagnostic"
        );
        codes += 1;
    }
    assert!(codes > 0);
    assert!(table.contains("W-LOOP-REPEAT"));
}

#[test]
fn live_retry_diagnostics_do_not_reintroduce_retired_codes() {
    let source = std::fs::read_to_string(root().join("docs/spec/retry.md")).unwrap();
    let registry = std::fs::read_to_string(root().join("docs/spec/diagnostics.md")).unwrap();
    let table = source
        .split_once("## 7. Named diagnostics")
        .unwrap()
        .1
        .split_once("## 8.")
        .unwrap()
        .0;
    let codes: Vec<_> = table
        .lines()
        .filter_map(|row| row.split('|').nth(1))
        .map(|code| code.trim().trim_matches('`'))
        .filter(|code| code.starts_with("E-") || code.starts_with("W-"))
        .collect();
    assert_eq!(
        codes,
        ["E-RETRY-HOST", "E-RETRY", "E-RETRY-CASES", "E-RETRY-EFFECT"]
    );
    for code in codes {
        let registered = registry
            .lines()
            .find(|line| line.starts_with(&format!("| {code} |")))
            .unwrap_or_else(|| panic!("unregistered Retry diagnostic {code}"));
        assert_ne!(
            registered.split('|').nth(2).unwrap().trim(),
            "retired",
            "retry.md still presents retired {code} as an active diagnostic"
        );
    }
    assert!(table.contains("`E-RETRY-ATTRIBUTE` was retired"));
}

#[test]
fn current_journal_tables_include_retry_retention_without_saga_key_rules() {
    let source = std::fs::read_to_string(root().join("docs/spec/identity.md")).unwrap();
    for (key, name) in [(41, "deadlines"), (44, "closed_at")] {
        assert!(
            source.contains(&format!("| {key} | {name} |")),
            "identity.md omits the unsealed field {key}: {name}"
        );
    }
    let deadline_ids = source
        .lines()
        .find(|line| line.starts_with("| 24 | deadline_ids |"))
        .unwrap();
    assert!(deadline_ids.contains("Loop") && deadline_ids.contains("Retry"));
    let key = source
        .lines()
        .find(|line| line.starts_with("| 29 | call_key |"))
        .unwrap();
    assert!(
        !key.contains("E-COMPENSATE-KEY") && !key.contains("compensable"),
        "the optional partner key is not a Saga admission rule"
    );
}

#[test]
fn whitepaper_retry_example_checks_with_its_real_contract() {
    let paper = std::fs::read_to_string(root().join("WHITEPAPER.md")).unwrap();
    let declaration = paper
        .split("```rastok\n")
        .find(|block| block.starts_with("connector partner : HttpClient + Retry"))
        .unwrap()
        .split_once("```")
        .unwrap()
        .0;
    let source = format!(
        "graph demo : App {{\ninput in: array<byte>\n{declaration}\nin -> partner\npartner.out -> nothing\npartner.exit -> nothing\n}}"
    );
    rastok::compiler::compile(
        &[&source],
        &rastok::connector::contract::ContractCatalog::try_m0().unwrap(),
    )
    .unwrap();
}

#[test]
fn public_dsl_excerpts_do_not_use_removed_effect_or_cost_syntax() {
    let mut files = ["README.md", "WHITEPAPER.md", "docs/spec/instances.md"]
        .map(|path| root().join(path))
        .to_vec();
    let mut directories = vec![root().join("docs/site")];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                directories.push(path);
            } else if path.extension().is_some_and(|extension| extension == "md") {
                files.push(path);
            }
        }
    }
    files.sort();
    for path in files {
        let source = std::fs::read_to_string(&path).unwrap();
        let mut in_dsl = false;
        for (index, line) in source.lines().enumerate() {
            let line = line.trim();
            if line.starts_with("```") {
                in_dsl = matches!(line, "```rastok" | "```rkg");
            } else if in_dsl {
                // Migration prose may name retired syntax; current DSL excerpts may not use it.
                let words: Vec<_> = line.split_whitespace().collect();
                assert!(
                    !words.windows(2).any(|pair| pair == ["effect", "="])
                        && !line.contains("effect=")
                        && !line.contains("@cost("),
                    "{}:{} contains removed DSL syntax",
                    path.display(),
                    index + 1
                );
            }
        }
    }
}

#[test]
fn ci_compilation_uses_locked_dependency_resolution() {
    let source = std::fs::read_to_string(root().join(".github/workflows/ci.yml")).unwrap();
    let workflow: serde_yaml_ng::Value = serde_yaml_ng::from_str(&source).unwrap();
    let mut commands = 0;
    for (job, value) in workflow["jobs"].as_mapping().unwrap() {
        for step in value["steps"].as_sequence().unwrap() {
            let Some(run) = step["run"].as_str() else {
                continue;
            };
            for line in run.lines() {
                let words: Vec<_> = line.split_whitespace().collect();
                let Some(cargo) = words.iter().position(|word| *word == "cargo") else {
                    continue;
                };
                if matches!(
                    words.get(cargo + 1),
                    Some(&("build" | "check" | "clippy" | "test" | "doc" | "run"))
                ) {
                    commands += 1;
                    assert!(
                        words[cargo + 2..].contains(&"--locked"),
                        "{}: {line}",
                        job.as_str().unwrap()
                    );
                }
            }
        }
    }
    assert!(commands > 0, "the workflow must contain compilation checks");
}

#[test]
fn the_editor_package_is_data_only_and_the_site_grammar_resolves() {
    let editor = root().join("editors/vscode/rastok-dsl");
    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(editor.join("package.json")).unwrap())
            .unwrap();
    assert!(manifest.get("dependencies").is_none() && manifest.get("main").is_none());
    let grammar: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(editor.join("syntaxes/rkg.tmLanguage.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(grammar["scopeName"], "source.rkg");
    fn visit(value: &serde_json::Value, repository: &serde_json::Value) {
        match value {
            serde_json::Value::Object(fields) => {
                if let Some(include) = fields.get("include").and_then(|v| v.as_str()) {
                    assert!(
                        repository.get(include.strip_prefix('#').unwrap()).is_some(),
                        "{include}"
                    );
                }
                for child in fields.values() {
                    visit(child, repository);
                }
            }
            serde_json::Value::Array(values) => {
                for value in values {
                    visit(value, repository);
                }
            }
            _ => {}
        }
    }
    visit(&grammar, &grammar["repository"]);
    let _: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(editor.join("language-configuration.json")).unwrap(),
    )
    .unwrap();
}

#[test]
fn publication_assets_have_the_documented_dimensions_and_retained_provenance() {
    let assets = root().join("docs/site/assets");
    for name in [
        "webhook-before.png",
        "webhook-backoff.png",
        "webhook-completed.png",
        "webhook-tour.png",
        "debugger-overview.png",
        "debugger-hover.png",
        "debugger-assertion.png",
        "debugger-selection.png",
    ] {
        let png = std::fs::read(assets.join(name)).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(
            u32::from_be_bytes(png[16..20].try_into().unwrap()),
            1352,
            "{name}"
        );
        assert_eq!(
            u32::from_be_bytes(png[20..24].try_into().unwrap()),
            760,
            "{name}"
        );
    }
    let animation = std::fs::read(assets.join("webhook-tour.png")).unwrap();
    let mut offset = 8;
    let mut animation_controls = 0;
    let mut frames = 0;
    while offset < animation.len() {
        let length = u32::from_be_bytes(animation[offset..offset + 4].try_into().unwrap()) as usize;
        let kind = &animation[offset + 4..offset + 8];
        let data = &animation[offset + 8..offset + 8 + length];
        match kind {
            b"acTL" => {
                animation_controls += 1;
                assert_eq!(u32::from_be_bytes(data[..4].try_into().unwrap()), 120);
                assert_eq!(u32::from_be_bytes(data[4..8].try_into().unwrap()), 0);
            }
            b"fcTL" => {
                frames += 1;
                // The capture holds each recorded position for a quarter second.
                assert_eq!(u16::from_be_bytes(data[20..22].try_into().unwrap()), 1);
                assert_eq!(u16::from_be_bytes(data[22..24].try_into().unwrap()), 4);
            }
            _ => {}
        }
        offset += length + 12;
    }
    assert_eq!(animation_controls, 1);
    assert_eq!(frames, 120);
    let evidence: serde_json::Value =
        serde_json::from_slice(&std::fs::read(assets.join("webhook-capture.json")).unwrap())
            .unwrap();
    assert_eq!(evidence["scenario"], "webhook.timeout_then_success");
    assert_eq!(evidence["animation"]["format"], "apng");
    assert_eq!(evidence["animation"]["seconds"], 30);
    let transitions = evidence["animation"]["transitions"].as_array().unwrap();
    assert_eq!(transitions.len(), 120);
    assert_eq!(transitions.first().unwrap(), 0);
    assert_eq!(
        transitions.last().unwrap(),
        &evidence["screenshots"]["completed"]
    );
    assert!(
        transitions
            .windows(2)
            .all(|pair| pair[0].as_u64() <= pair[1].as_u64())
    );
    let chapter =
        std::fs::read_to_string(root().join("docs/site/examples/04-webhook-to-partner.md"))
            .unwrap();
    for checkpoint in ["before", "backoff", "completed"] {
        let transition = evidence["screenshots"][checkpoint].as_u64().unwrap();
        assert!(
            chapter.contains(&format!(
                "transition {transition}](../assets/webhook-{checkpoint}.png)"
            )),
            "{checkpoint} caption must name the transition captured in the manifest"
        );
    }
    let guide: serde_json::Value =
        serde_json::from_slice(&std::fs::read(assets.join("debugger-capture.json")).unwrap())
            .unwrap();
    assert_eq!(guide["viewport"]["width"], 1352);
    assert_eq!(guide["viewport"]["height"], 760);
    assert_eq!(guide["screenshots"].as_object().unwrap().len(), 4);
    assert_eq!(guide["screenshots"]["debugger-overview"]["badges"], 7);
    assert_eq!(
        guide["screenshots"]["debugger-overview"]["scenario"],
        "webhook.timeout_then_success"
    );
    for (name, capture) in guide["screenshots"].as_object().unwrap() {
        assert!(assets.join(format!("{name}.png")).is_file());
        let digest = capture["sha256"].as_str().unwrap();
        assert_eq!(digest.len(), 64);
        assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(capture["transition"].as_u64().is_some());
    }
}
