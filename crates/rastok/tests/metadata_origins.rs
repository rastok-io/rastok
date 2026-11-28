//! A required application field must have been written on every incoming route.

use rastok::compiler::compile;
use rastok::connector::contract::ContractCatalog;

#[test]
fn a_passive_graph_checks_its_own_admission_key_at_its_input() {
    let catalog = ContractCatalog::try_m0().unwrap();
    let source = include_str!("fixtures/language_0_2/subgraph-origins.rkg")
        .replace("graph plain {", "graph plain { instance = { key = meta.app.id as string }; lifetime = { kind = persistent }")
        .replace("on in { out = meta.app.id as string }", "on in { out = data }");
    let errors = compile(&[&source], &catalog)
        .expect_err("the subgraph key reads before the child handler runs");
    assert!(
        errors
            .diagnostics()
            .iter()
            .any(|d| d.code().as_str() == "E-META-ZONE"
                && d.message().contains("`plain`")
                && d.message().contains("`direct`")),
        "{errors:?}"
    );
}

#[test]
fn guards_predicates_and_bindings_follow_their_trigger_not_the_whole_owner() {
    let catalog = ContractCatalog::try_m0().unwrap();
    let source = include_str!("fixtures/language_0_2/unwritten-root.rkg");
    for handler in [
        "on in where meta.app.id == data { out = data }",
        "on in match { meta.app.id == data => out = data; _ => out = data }",
        "on in { val id = meta.app.id as string; out = id }",
    ] {
        let direct = source.replace("on in { out = meta.app.id as string }", handler);
        let missing = compile(&[&direct], &catalog).expect_err("the direct input was not tagged");
        assert!(
            missing
                .diagnostics()
                .iter()
                .any(|d| d.code().as_str() == "E-META-ZONE" && d.message().contains("`direct`")),
            "{missing:?}"
        );
        let proven = direct.replace("direct -> read", "direct -> tag");
        compile(&[&proven], &catalog).expect("both inputs now pass through the writer");
    }
}

#[test]
fn a_driven_connector_and_its_reply_retain_the_origin_until_an_emission_writes() {
    let catalog = ContractCatalog::try_m0().unwrap();
    let source = include_str!("fixtures/language_0_2/unwritten-url.rkg")
        .replace("\"https://x.example.test/\" + (meta.app.kind as string)", "\"https://x.example.test/\"")
        .replace("call.out -> out", "operator read { input in: variant; output out: variant; on in { out = meta.app.kind as variant } }\n  call.out -> read -> out");
    let bag = compile(&[&source], &catalog)
        .expect_err("a reply cannot supply the missing application field");
    assert!(
        bag.diagnostics()
            .iter()
            .any(|d| d.code().as_str() == "E-META-ZONE"
                && d.message().contains("`read`")
                && d.message().contains("`direct`")),
        "{bag:?}"
    );
    compile(
        &[&source.replace(
            "out = body as variant",
            "out = { meta.app.kind = data; data = body as variant }",
        )],
        &catalog,
    )
    .expect("both routes write before the Call");
}

#[test]
fn name_the_world_origin_that_does_not_supply_the_read() {
    let catalog = ContractCatalog::try_m0().unwrap();
    for (source, owner, field, origin) in [
        (
            include_str!("fixtures/language_0_2/unwritten-inbound.rkg"),
            "read",
            "id",
            "other.out",
        ),
        (
            include_str!("fixtures/language_0_2/branch-omits-field.rkg"),
            "read",
            "id",
            "in",
        ),
        (
            include_str!("fixtures/language_0_2/subgraph-origins.rkg"),
            "read2",
            "id",
            "direct",
        ),
        (
            include_str!("fixtures/language_0_2/unwritten-url.rkg"),
            "call",
            "kind",
            "direct",
        ),
        (
            include_str!("fixtures/language_0_2/unwritten-key.rkg"),
            "keyed",
            "id",
            "direct",
        ),
        (
            include_str!("fixtures/language_0_2/per-handler-write.rkg"),
            "read",
            "id",
            "b",
        ),
        (
            include_str!("fixtures/language_0_2/unwritten-root.rkg"),
            "read",
            "id",
            "direct",
        ),
    ] {
        let bag = compile(&[source], &catalog).expect_err("an unwritten route must refuse");
        let errors: Vec<_> = bag
            .diagnostics()
            .iter()
            .filter(|d| d.code().to_string() == "E-META-ZONE")
            .collect();
        assert_eq!(errors.len(), 1, "{owner}: {bag:?}");
        let diagnostic = errors[0];
        let path = format!("meta.app.{field}");
        for (key, value) in [
            ("field", path.as_str()),
            ("owner", owner),
            ("origin", origin),
        ] {
            assert!(
                diagnostic
                    .fields()
                    .iter()
                    .any(|(k, v)| (*k, v.as_str()) == (key, value)),
                "{diagnostic:?}"
            );
        }
        assert!(diagnostic.message().contains(&format!("meta.app.?{field}")));
        assert!(
            diagnostic
                .spans()
                .iter()
                .any(|span| source[span.range()].contains(&path)),
            "{diagnostic:?}"
        );
    }
}
