//! OpenAPI reading against small hand-written specs.

use std::path::Path;

use ledgeline_fetcher::config::JsonPath;
use ledgeline_fetcher::spec::{self, LoadOptions, ParamLocation, Spec};
use url::Url;

fn fixtures() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/spec"))
}

async fn fixture(name: &str) -> Spec {
    spec::load(name, fixtures(), &LoadOptions::default())
        .await
        .expect("fixture loads")
}

fn params(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn path(p: &str) -> JsonPath {
    JsonPath(p.to_string())
}

#[tokio::test]
async fn resolves_ref_params_and_merges_levels() {
    let spec = fixture("servers-params.json").await;
    let op = spec.operation("listTransactions").unwrap();
    assert_eq!(op.method, "GET");
    assert_eq!(op.path, "/accounts/{account}/transactions");
    // First server, variables from defaults, trailing slash dropped.
    assert_eq!(op.server, "https://eu.api.example.com/v2");
    let summary: Vec<_> = op
        .parameters
        .iter()
        .map(|p| (p.name.as_str(), p.location, p.required))
        .collect();
    assert_eq!(
        summary,
        [
            // A chained $ref, and path parameters are always required.
            ("account", ParamLocation::Path, true),
            ("since", ParamLocation::Query, false),
            // The operation's `limit` overrides the path-level one.
            ("limit", ParamLocation::Query, true),
            ("X-Request-Id", ParamLocation::Header, false),
            ("session", ParamLocation::Cookie, false),
        ]
    );
}

#[tokio::test]
async fn path_and_operation_servers_override() {
    let spec = fixture("servers-params.json").await;
    assert_eq!(
        spec.operation("getReport").unwrap().server,
        "https://reports.example.com/r"
    );
    // No operationId: found by method and path, operation servers win.
    let post = spec.operation("POST /reports/{ref}").unwrap();
    assert_eq!(post.id, "POST /reports/{ref}");
    assert_eq!(post.server, "https://write.example.com");
}

#[tokio::test]
async fn relative_servers_need_a_url_origin() {
    let bytes = std::fs::read(fixtures().join("servers-params.json")).unwrap();
    let local = Spec::from_slice(&bytes, None).unwrap();
    let err = local.operation("relative").unwrap_err().to_string();
    assert!(err.contains("relative"), "{err}");

    let origin = Url::parse("https://docs.example.com/specs/api.json").unwrap();
    let remote = Spec::from_slice(&bytes, Some(origin)).unwrap();
    assert_eq!(
        remote.operation("relative").unwrap().server,
        "https://docs.example.com/api"
    );
}

#[tokio::test]
async fn operation_lookup_falls_back_and_suggests() {
    let spec = fixture("servers-params.json").await;
    assert_eq!(
        spec.operation("LISTTRANSACTIONS").unwrap().id,
        "listTransactions"
    );
    let err = spec.operation("Transactions").unwrap_err().to_string();
    assert!(err.contains("listTransactions"), "{err}");
}

#[tokio::test]
async fn builds_requests() {
    let spec = fixture("servers-params.json").await;
    let op = spec.operation("listTransactions").unwrap();
    let built = spec::build_url(
        &op,
        &params(&[
            ("account", "acc 1/2"),
            ("since", "2026-01-01"),
            ("x-request-id", "abc"),
            ("status", "posted"),
            ("session", "s"),
        ]),
    )
    .unwrap();
    assert_eq!(
        built.url,
        "https://eu.api.example.com/v2/accounts/acc%201%2F2/transactions"
    );
    assert_eq!(
        built.query,
        params(&[("since", "2026-01-01"), ("status", "posted")])
    );
    assert_eq!(built.headers, params(&[("x-request-id", "abc")]));
    let warnings = built.warnings.join("\n");
    assert!(
        warnings.contains("`status` isn't in the spec"),
        "{warnings}"
    );
    assert!(
        warnings.contains("cookie parameter `session`"),
        "{warnings}"
    );
    assert!(
        warnings.contains("required query parameter `limit`"),
        "{warnings}"
    );
}

#[tokio::test]
async fn missing_path_param_is_named() {
    let spec = fixture("servers-params.json").await;
    let op = spec.operation("listTransactions").unwrap();
    let err = spec::build_url(&op, &[]).unwrap_err().to_string();
    assert!(err.contains("path parameter `account`"), "{err}");
}

#[tokio::test]
async fn multi_segment_path_params_keep_slashes() {
    let spec = fixture("servers-params.json").await;
    let op = spec.operation("getReport").unwrap();
    let built = spec::build_url(&op, &params(&[("ref", "2026/q1")])).unwrap();
    assert_eq!(built.url, "https://reports.example.com/r/reports/2026/q1");
    assert!(built.warnings.is_empty());
}

#[tokio::test]
async fn fields_of_a_bare_list_and_other_json_media() {
    let spec = fixture("servers-params.json").await;
    let list = spec.operation("listTransactions").unwrap();
    assert_eq!(spec.response_fields(&list, None).unwrap(), ["id", "amount"]);
    // A 2XX response with a vendor +json media type.
    let report = spec.operation("getReport").unwrap();
    assert_eq!(spec.response_fields(&report, None).unwrap(), ["id"]);
    let none = spec.operation("POST /reports/{ref}").unwrap();
    let err = spec.response_fields(&none, None).unwrap_err().to_string();
    assert!(err.contains("no JSON schema"), "{err}");
}

#[tokio::test]
async fn fields_through_records_path_all_of_one_of() {
    let spec = fixture("schemas.json").await;
    let op = spec.operation("listRows").unwrap();
    let fields = spec
        .response_fields(&op, Some(&path("$.data.rows")))
        .unwrap();
    assert_eq!(
        fields,
        [
            // In the schema's own order. allOf: Base's fields, then the
            // extension's.
            "id",
            "created",
            "amount",
            // A list of scalars is one path.
            "tags",
            "lines[].sku",
            "lines[].qty",
            // A free-form object is one value.
            "meta",
            // oneOf: the union of both branches' fields.
            "party.name",
            "party.email",
            "party.vat",
            // anyOf string|null is a scalar.
            "note",
        ]
    );
    // Without a records path, the envelope itself.
    assert_eq!(
        spec.response_fields(&op, None).unwrap()[..2],
        ["data.total", "data.rows[].id"]
    );
    let err = spec
        .response_fields(&op, Some(&path("data.nope")))
        .unwrap_err()
        .to_string();
    assert!(err.contains("`nope`"), "{err}");
}

#[tokio::test]
async fn cycles_stop_at_the_repeated_schema() {
    let spec = fixture("schemas.json").await;
    let op = spec.operation("getTree").unwrap();
    assert_eq!(
        spec.response_fields(&op, None).unwrap(),
        ["name", "parent", "children"]
    );
}

#[tokio::test]
async fn depth_is_capped() {
    let spec = fixture("schemas.json").await;
    let op = spec.operation("getDeep").unwrap();
    assert_eq!(spec::MAX_FIELD_DEPTH, 6);
    assert_eq!(
        spec.response_fields(&op, None).unwrap(),
        ["a.b.c.d.e.f", "a.b.c.d.e.leaf6", "top"]
    );
}

#[tokio::test]
async fn missing_and_yaml_files_are_spec_errors() {
    let err = spec::load("nope.json", fixtures(), &LoadOptions::default())
        .await
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("spec:"), "{err}");
    let err = spec::load("api.yaml", fixtures(), &LoadOptions::default())
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("YAML"), "{err}");
}
