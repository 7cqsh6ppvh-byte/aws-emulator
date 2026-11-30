// SPDX-License-Identifier: CC0-1.0

//! What a minted `serviceArn` SAYS, end to end over HTTP.
//!
//! RULE: the resource segment of a service ARN this service mints names the service it
//! identifies — `service/<name>:<id>`, where `<name>` is the `name` the create request
//! supplied and `<id>` is a freshly minted six-character lower-case alphanumeric suffix, so
//! a client can read the service's name back out of the ARN and match it against a
//! name-scoped resource pattern, and two creates under one name never share an ARN.
//!
//! The suites are TABLES over what the rule generalises over — the name's length, its
//! character classes, its case, and the Region the ARN is minted in — not one recorded
//! request. Every row also drives the ARN back through the readers that resolve one, so a
//! colon-bearing resource segment stays resolvable.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The account every emulated ARN carries.
const ACCOUNT: &str = "000000000000";

/// How many characters the minted suffix carries, and the characters it is drawn from.
const SUFFIX_LEN: usize = 6;

fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_resiliencehubv2_ngrhservicecore::EmulatedService::new(engine),
    );
    router
}

/// Drive one request, signed for `scope_region` so the ARNs it mints carry that Region.
///
/// Signature verification is off for these tests, so the credential only has to parse.
async fn call(
    router: &MultiServiceRouter,
    scope_region: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY00000000/20260101/{scope_region}\
         /resiliencehub/aws4_request, SignedHeaders=host;x-amz-date, \
         Signature=0123456789abcdef"
    );
    let payload = body
        .map(|value| serde_json::to_vec(&value).expect("a JSON body serializes"))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization)
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("a valid test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The simplest body that satisfies `CreateService`'s required members.
fn minimal(name: &str, region: &str) -> Value {
    json!({
        "name": name,
        "regions": [region],
        "permissionModel": {"invokerRoleName": "ResilienceHubRole"},
    })
}

/// Create `name` in `scope_region` and answer the ARN the service minted, failing the test
/// if the call did not succeed.
async fn create_named(router: &MultiServiceRouter, case: &str, scope_region: &str, name: &str) -> String {
    let (status, body) = call(
        router,
        scope_region,
        "POST",
        "/v2/create-service",
        Some(minimal(name, scope_region)),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: creating {name} expected 200, got {status} {body:?}"
    );
    body["service"]["serviceArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no service.serviceArn in {body:?}"))
        .to_string()
}

/// The minted suffix of `arn`, asserting the whole ARN has the form the rule states for a
/// service named `name` in `region`: `arn:aws:resiliencehub:<region>:<account>:service/<name>:<id>`
/// with `<id>` six lower-case alphanumerics.
fn assert_arn_names(case: &str, arn: &str, name: &str, region: &str) -> String {
    let expected_prefix = format!("arn:aws:resiliencehub:{region}:{ACCOUNT}:service/{name}:");
    assert!(
        arn.starts_with(&expected_prefix),
        "case {case:?}: expected an ARN under {expected_prefix}, got {arn:?}"
    );
    let suffix = &arn[expected_prefix.len()..];
    assert_eq!(
        suffix.chars().count(),
        SUFFIX_LEN,
        "case {case:?}: expected a {SUFFIX_LEN}-character minted suffix, got {suffix:?}"
    );
    assert!(
        suffix
            .chars()
            .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase()),
        "case {case:?}: expected a lower-case alphanumeric minted suffix, got {suffix:?}"
    );
    // And the name a client reads back OUT of the ARN is the one it created the service
    // under: the resource segment is `service/<name>:<id>` and nothing else.
    let resource_segment = arn
        .splitn(6, ':')
        .nth(5)
        .unwrap_or_else(|| panic!("case {case:?}: {arn:?} carries no resource segment"));
    assert_eq!(
        resource_segment,
        format!("service/{name}:{suffix}"),
        "case {case:?}: expected the resource segment to name {name}, got {resource_segment:?}"
    );
    suffix.to_string()
}

/// RULE applied over the class of names `EntityName` admits (`@length 2..60`, `@pattern
/// ^[A-Za-z0-9][A-Za-z0-9_\-]{1,59}$`, from
/// `smithy_query(query="shape", shape="EntityName")`): the rows differ along length (both
/// published bounds), character class (digits, `_`, `-`), case, and whether the name itself
/// repeats the ARN's resource token.
#[tokio::test]
async fn a_minted_service_arn_names_the_service_it_identifies() {
    let router = emulator();
    let sixty_character_name = "n".repeat(60);
    let names = [
        ("the 2-character lower bound", "ab".to_string()),
        ("the 60-character upper bound", sixty_character_name),
        ("a name starting with a digit", "9lives-svc".to_string()),
        ("underscores and hyphens", "my_service-name_1".to_string()),
        ("mixed case", "MixedCase-Service".to_string()),
        ("the resource token as the name", "service".to_string()),
        ("a name that looks like an id", "svc-abc123".to_string()),
    ];

    for (case, name) in names {
        let arn = create_named(&router, case, "us-east-1", &name).await;
        assert_arn_names(case, &arn, &name, "us-east-1");

        // The ARN a create minted is one a read of the service answers from, unchanged.
        let (status, read) = call(
            &router,
            "us-east-1",
            "GET",
            &format!("/v2/get-service?serviceArn={arn}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a minted ARN must be readable, got {status} {read:?}"
        );
        assert_eq!(
            read["service"]["serviceArn"].as_str(),
            Some(arn.as_str()),
            "case {case:?}: expected the stored ARN {arn}, got {:?}",
            read["service"]["serviceArn"]
        );
        assert_eq!(
            read["service"]["name"].as_str(),
            Some(name.as_str()),
            "case {case:?}: expected the stored name {name}, got {:?}",
            read["service"]["name"]
        );
    }
}

/// RULE: the minted suffix is minted FRESH on every create, so no two services share an
/// ARN — including one created under a name a deleted service used.
///
/// The rows differ along how the names relate: distinct names, and the same name re-used
/// after a delete.
#[tokio::test]
async fn every_create_mints_a_fresh_suffix() {
    let router = emulator();
    let case = "distinct names";
    let mut minted = Vec::new();
    for index in 0..6 {
        let name = format!("fresh-svc-{index}");
        let arn = create_named(&router, case, "us-east-1", &name).await;
        assert_arn_names(case, &arn, &name, "us-east-1");
        minted.push(arn);
    }
    let mut unique = minted.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(
        unique.len(),
        minted.len(),
        "case {case:?}: expected {} distinct ARNs, got {minted:?}",
        minted.len()
    );

    // The same name, re-used after the service that held it is gone: a NEW service, so a
    // new suffix and a different ARN.
    let case = "a name re-used after a delete";
    let reused = "reused-svc";
    let first = create_named(&router, case, "us-east-1", reused).await;
    let first_suffix = assert_arn_names(case, &first, reused, "us-east-1");
    let (status, deleted) = call(
        &router,
        "us-east-1",
        "POST",
        "/v2/delete-service",
        Some(json!({"serviceArn": first})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: deleting {first} expected 200, got {status} {deleted:?}"
    );
    let second = create_named(&router, case, "us-east-1", reused).await;
    let second_suffix = assert_arn_names(case, &second, reused, "us-east-1");
    assert_ne!(
        first_suffix, second_suffix,
        "case {case:?}: expected a freshly minted suffix, got {first_suffix} twice"
    );
    assert_ne!(
        first, second,
        "case {case:?}: expected a different ARN for the second service, got {second}"
    );
}

/// RULE: a minted ARN carries the Region the request's credential scope names, and the name
/// is interpolated the same way in every Region and partition-eligible Region form.
#[tokio::test]
async fn a_minted_service_arn_names_the_service_in_every_region() {
    // Each row is a Region of `AwsRegion`'s modelled form (from
    // `smithy_query(query="shape", shape="AwsRegion")`): a plain one, a `gov` one and an
    // `iso` one.
    let regions = ["us-east-1", "eu-west-3", "us-gov-east-1", "us-iso-east-1"];
    for region in regions {
        let router = emulator();
        let name = "regional-svc";
        let arn = create_named(&router, region, region, name).await;
        assert_arn_names(region, &arn, name, region);
    }
}

/// RULE: every reader that resolves a `serviceArn` resolves the minted form — the colon in
/// the resource segment is part of the identifier, not a separator a reader stops at.
///
/// The rows are the operations that resolve one: the read, the listing, the update and the
/// delete, plus the read AFTER the delete, which must report the service gone.
#[tokio::test]
async fn the_minted_arn_resolves_on_every_reader() {
    let router = emulator();
    let case = "a colon-bearing resource segment";
    let name = "resolvable-svc";
    let arn = create_named(&router, case, "us-east-1", name).await;
    assert_arn_names(case, &arn, name, "us-east-1");

    let (status, read) = call(
        &router,
        "us-east-1",
        "GET",
        &format!("/v2/get-service?serviceArn={arn}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetService expected 200, got {status} {read:?}"
    );

    let (status, listed) = call(&router, "us-east-1", "GET", "/v2/list-services", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListServices expected 200, got {status} {listed:?}"
    );
    let summary_arns: Vec<&str> = listed["serviceSummaries"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no serviceSummaries array in {listed:?}"))
        .iter()
        .filter_map(|summary| summary["serviceArn"].as_str())
        .collect();
    assert_eq!(
        summary_arns,
        vec![arn.as_str()],
        "case {case:?}: expected the listing to report the minted ARN, got {summary_arns:?}"
    );

    let (status, updated) = call(
        &router,
        "us-east-1",
        "POST",
        "/v2/update-service",
        Some(json!({"serviceArn": arn, "description": "resolved by its minted ARN"})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdateService expected 200, got {status} {updated:?}"
    );
    assert_eq!(
        updated["service"]["serviceArn"].as_str(),
        Some(arn.as_str()),
        "case {case:?}: an update keeps the service's identity, got {:?}",
        updated["service"]["serviceArn"]
    );

    let (status, deleted) = call(
        &router,
        "us-east-1",
        "POST",
        "/v2/delete-service",
        Some(json!({"serviceArn": arn})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteService expected 200, got {status} {deleted:?}"
    );
    assert_eq!(
        deleted["serviceArn"].as_str(),
        Some(arn.as_str()),
        "case {case:?}: a delete answers the ARN it removed, got {:?}",
        deleted["serviceArn"]
    );

    let (status, gone) = call(
        &router,
        "us-east-1",
        "GET",
        &format!("/v2/get-service?serviceArn={arn}"),
        None,
    )
    .await;
    assert_eq!(
        status, 404,
        "case {case:?}: a deleted service is gone, got {status} {gone:?}"
    );
    // The refusal names the service's own identifier: the minted field of the resource
    // segment, which carries neither the type token nor the name beside it.
    let message = gone["message"].as_str().unwrap_or_default();
    let minted = arn.rsplit(':').next().unwrap_or_default();
    assert_eq!(
        message,
        format!("Service not found: {minted}"),
        "case {case:?}: expected the refusal to name the service's minted identifier, got \
         {message:?}"
    );
}
