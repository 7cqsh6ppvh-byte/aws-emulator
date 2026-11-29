// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of the IDENTITY a `ListBlueprints` item carries: a listing
//! is an enumeration a caller keys by the name it created the blueprint under, so every
//! item reports the blueprint's stored name, the stage the item names and the instant it
//! was last written, beside its ARN and creation instant.
//!
//! Every case drives the real `restJson1` wire path — `MultiServiceRouter::dispatch`
//! with a signed-looking request — so routing, HTTP binding, constraint validation, the
//! handler and response serialization are all exercised, exactly as an AWS SDK
//! `bedrock-data-automation` client would.
//!
//! The suites are TABLE-driven: the rows differ in the FORM of the name (both
//! `BlueprintName` character classes and both its length bounds), in the stage the
//! create names, in how many blueprints the store holds, in the page size the walk
//! uses, and in whether a version has been cut — because the rule is a property of the
//! projection and not of any one request.

use std::collections::BTreeMap;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_bedrockdataautomation_amazonbedrockkeystonebuildtimeservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::support::{encode_label, string_at, timestamp_at};

/// A SigV4 `Authorization` header for this service's signing name (`bedrock`, per
/// `OPERATIONS.md`), which is what `can_handle` resolves the route key from.
fn authorization() -> String {
    "AWS4-HMAC-SHA256 Credential=AKIDTESTKEY/20240101/us-east-1/bedrock/aws4_request, \
     SignedHeaders=host, Signature=0123456789abcdef"
        .to_string()
}

/// The emulator under test: one shared engine, one mounted service, request
/// authentication off so the suite signs nothing for real.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// Dispatch one request and return its status and decoded JSON body (`Value::Null` for
/// an empty body).
async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "bedrock-data-automation.amazonaws.com")
        .header("content-type", "application/json")
        .header("authorization", authorization())
        .body(Bytes::from(
            serde_json::to_vec(body).expect("serializable body"),
        ))
        .expect("a valid test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let decoded = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, decoded)
}

/// `CreateBlueprint` (`@http {method: PUT, uri: /blueprints/}`) -> the created
/// `blueprint` object.
async fn create_blueprint(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    stage: Option<&str>,
) -> Value {
    let mut body = json!({
        "blueprintName": name,
        "type": "DOCUMENT",
        "schema": r#"{"class":"invoice"}"#,
    });
    if let Some(stage) = stage {
        body["blueprintStage"] = json!(stage);
    }
    let (status, payload) = call(router, "PUT", "/blueprints/", &body).await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected CreateBlueprint 201, got {status} with {payload:?}"
    );
    payload.get("blueprint").cloned().unwrap_or_else(|| {
        panic!("case {case:?}: CreateBlueprint returned no blueprint: {payload:?}")
    })
}

/// Every page of `ListBlueprints` for `body`, walked to the end, as one list of items.
async fn list_every_page(
    router: &MultiServiceRouter,
    case: &str,
    body: &Value,
    page_size: Option<i64>,
) -> Vec<Value> {
    let mut items = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut request = body.clone();
        if let Some(size) = page_size {
            request["maxResults"] = json!(size);
        }
        if let Some(ref token) = token {
            request["nextToken"] = json!(token);
        }
        let (status, payload) = call(router, "POST", "/blueprints/", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListBlueprints 200, got {status} with {payload:?}"
        );
        let page = payload["blueprints"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: blueprints is not a list: {payload:?}"))
            .clone();
        items.extend(page);
        token = payload
            .get("nextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if token.is_none() {
            return items;
        }
        assert!(
            items.len() < 1_000,
            "case {case:?}: pagination did not terminate after {} items",
            items.len()
        );
    }
}

/// Name forms spanning what `BlueprintName` admits: `@length(min: 1, max: 128)` and
/// `@pattern("^[a-zA-Z0-9-_]+$")`
/// (`smithy_query(query="shape", shape="BlueprintSummary")`, member `blueprintName`).
/// Each row is (case, name), and the hyphen/underscore/digit/mixed-case rows exercise
/// every character class the pattern admits, at both length bounds.
fn name_cases() -> Vec<(String, String)> {
    vec![
        ("single-character".to_string(), "b".to_string()),
        ("digits-only".to_string(), "20260101".to_string()),
        ("hyphenated".to_string(), "invoice-blueprint-v2".to_string()),
        (
            "underscored".to_string(),
            "invoice_blueprint_v2".to_string(),
        ),
        (
            "mixed-case-and-both-separators".to_string(),
            "Invoice-Blueprint_v2".to_string(),
        ),
        ("at-the-128-character-bound".to_string(), "n".repeat(128)),
    ]
}

/// The grounded rule: for every blueprint an account owns, some item of the listing
/// reports `blueprintName` equal to the name the create was handed, and that item's
/// `blueprintArn` is the ARN the create minted — so a caller can resolve the ARN from
/// the name it supplied, which is the only ARN-from-name lookup this API offers.
#[tokio::test]
async fn a_listing_reports_the_name_each_blueprint_was_created_under() {
    // The page sizes a walk uses, crossed with every name form: one item per page, two,
    // and the unpaged default, because the projection is a property of the item and not
    // of the page it lands in.
    for page_size in [Some(1i64), Some(2), None] {
        let case = format!("maxResults={page_size:?}");
        let router = emulator();
        let mut by_name: BTreeMap<String, String> = BTreeMap::new();
        for (row, name) in name_cases() {
            let case = format!("{case} {row}");
            let created = create_blueprint(&router, &case, &name, None).await;
            by_name.insert(name, string_at(&created, "blueprintArn", &case));
        }

        let items = list_every_page(&router, &case, &json!({}), page_size).await;
        assert_eq!(
            items.len(),
            by_name.len(),
            "case {case:?}: the listing reported {} items for {} blueprints: {items:?}",
            items.len(),
            by_name.len()
        );

        for (name, arn) in &by_name {
            let matches: Vec<&Value> = items
                .iter()
                .filter(|item| item.get("blueprintName").and_then(Value::as_str) == Some(name))
                .collect();
            assert_eq!(
                matches.len(),
                1,
                "case {case:?}: expected exactly one item named {name:?}, got {}: {items:?}",
                matches.len()
            );
            assert_eq!(
                string_at(matches[0], "blueprintArn", &case),
                *arn,
                "case {case:?}: the item named {name:?} reports another ARN: {:?}",
                matches[0]
            );

            // Round trip: the ARN resolved from the listing reads back as the same
            // blueprint, under the same name.
            let uri = format!("/blueprints/{}/", encode_label(arn));
            let (status, payload) = call(&router, "POST", &uri, &json!({})).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected GetBlueprint 200 for {name:?}, got {status} with \
                 {payload:?}"
            );
            let read = payload
                .get("blueprint")
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: GetBlueprint returned no blueprint"));
            assert_eq!(
                string_at(&read, "blueprintName", &case),
                *name,
                "case {case:?}: the read of {arn} reports another name: {read:?}"
            );
        }
    }
}

/// The item's `blueprintStage` and `lastModifiedTime` come from the record too, and they
/// MOVE with it: the rows differ in the stage the create names and in whether the
/// blueprint has since been updated (which rewrites its schema at a stage and moves that
/// stage's last-modified instant).
#[tokio::test]
async fn a_listing_item_reports_the_stage_and_write_instant_the_read_does() {
    // `smithy_query(shape="BlueprintStage")` -> `["DEVELOPMENT", "LIVE"]`, plus the
    // absent case the create picks a stage for.
    let cases: &[(&str, Option<&str>, bool)] = &[
        ("stage-absent-untouched", None, false),
        ("stage-absent-updated", None, true),
        ("development-untouched", Some("DEVELOPMENT"), false),
        ("development-updated", Some("DEVELOPMENT"), true),
        ("live-untouched", Some("LIVE"), false),
        ("live-updated", Some("LIVE"), true),
    ];

    for (case, stage, updated) in cases {
        let router = emulator();
        let name = format!("stage-item-{}", case.replace('-', "_"));
        let created = create_blueprint(&router, case, &name, *stage).await;
        let arn = string_at(&created, "blueprintArn", case);
        let uri = format!("/blueprints/{}/", encode_label(&arn));

        if *updated {
            let (status, payload) = call(
                &router,
                "PUT",
                &uri,
                &json!({ "schema": r#"{"class":"invoice","rewritten":true}"# }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected UpdateBlueprint 200, got {status} with {payload:?}"
            );
        }

        let (status, payload) = call(&router, "POST", &uri, &json!({})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetBlueprint 200, got {status} with {payload:?}"
        );
        let read = payload
            .get("blueprint")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: GetBlueprint returned no blueprint"));

        let items = list_every_page(&router, case, &json!({}), None).await;
        assert_eq!(
            items.len(),
            1,
            "case {case:?}: expected one item, got {items:?}"
        );
        let item = &items[0];
        assert_eq!(
            string_at(item, "blueprintName", case),
            name,
            "case {case:?}: the item reports another name: {item:?}"
        );
        assert_eq!(
            string_at(item, "blueprintStage", case),
            string_at(&read, "blueprintStage", case),
            "case {case:?}: the item and the read disagree on the stage: {item:?} vs {read:?}"
        );
        assert_eq!(
            timestamp_at(item, "creationTime", case),
            timestamp_at(&read, "creationTime", case),
            "case {case:?}: the item and the read disagree on creationTime: {item:?}"
        );
        assert_eq!(
            timestamp_at(item, "lastModifiedTime", case),
            timestamp_at(&read, "lastModifiedTime", case),
            "case {case:?}: the item and the read disagree on lastModifiedTime: {item:?}"
        );
    }
}

/// A listing SCOPED to one stage serves each blueprint as it stands at that stage, the
/// way a stage-scoped read does: the rows copy a blueprint's content from each stage to
/// the other, so the two stages hold the same schema at different instants.
#[tokio::test]
async fn a_stage_scoped_listing_serves_each_blueprint_at_that_stage() {
    // Every ordered pair of the modelled stages
    // (`smithy_query(shape="BlueprintStage")` -> `["DEVELOPMENT", "LIVE"]`).
    let cases: &[(&str, &str)] = &[("DEVELOPMENT", "LIVE"), ("LIVE", "DEVELOPMENT")];

    for (source, target) in cases {
        let case = format!("{source}->{target}");
        let router = emulator();
        let name = format!("copied-bp-{}", source.to_lowercase());
        let created = create_blueprint(&router, &case, &name, Some(source)).await;
        let arn = string_at(&created, "blueprintArn", &case);

        let copy_uri = format!("/blueprints/{}/copy-stage", encode_label(&arn));
        let (status, payload) = call(
            &router,
            "PUT",
            &copy_uri,
            &json!({ "sourceStage": source, "targetStage": target }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CopyBlueprintStage 200, got {status} with {payload:?}"
        );

        for stage in [source, target] {
            let items = list_every_page(
                &router,
                &case,
                &json!({ "blueprintStageFilter": stage }),
                None,
            )
            .await;
            assert_eq!(
                items.len(),
                1,
                "case {case:?}: the {stage} listing reported {items:?}"
            );
            let item = &items[0];
            assert_eq!(
                string_at(item, "blueprintName", &case),
                name,
                "case {case:?}: the {stage} item reports another name: {item:?}"
            );
            assert_eq!(
                string_at(item, "blueprintStage", &case),
                *stage,
                "case {case:?}: the {stage} item names another stage: {item:?}"
            );

            // The stage-scoped read is the reference for that stage's write instant.
            let read_uri = format!("/blueprints/{}/", encode_label(&arn));
            let (status, payload) =
                call(&router, "POST", &read_uri, &json!({ "blueprintStage": stage })).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected a {stage}-scoped GetBlueprint 200, got {status} with \
                 {payload:?}"
            );
            let read = payload
                .get("blueprint")
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: GetBlueprint returned no blueprint"));
            assert_eq!(
                timestamp_at(item, "lastModifiedTime", &case),
                timestamp_at(&read, "lastModifiedTime", &case),
                "case {case:?}: the {stage} item and the {stage} read disagree on \
                 lastModifiedTime: {item:?} vs {read:?}"
            );
        }

        // `ALL` (and an unscoped listing) serves the blueprint as it stands at the stage
        // it was last written at, which the copy made the target stage.
        for body in [json!({}), json!({ "blueprintStageFilter": "ALL" })] {
            let items = list_every_page(&router, &case, &body, None).await;
            assert_eq!(
                items.len(),
                1,
                "case {case:?}: the unscoped listing reported {items:?}"
            );
            assert_eq!(
                string_at(&items[0], "blueprintStage", &case),
                *target,
                "case {case:?}: an unscoped item must name the stage last written: {:?}",
                items[0]
            );
        }
    }
}
