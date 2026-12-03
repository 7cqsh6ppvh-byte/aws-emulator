// SPDX-License-Identifier: CC0-1.0

//! What a minted `systemId` IS, and that it names its system on every reader, end to end
//! over HTTP.
//!
//! RULE: a system's own identifier is a SHORT minted token — six lower-case alphanumerics,
//! the one minted-id alphabet and width this service hands out — carried verbatim as the
//! resource segment of the system ARN (`system/<id>`) and reported as `System$systemId` by
//! every reader of the system and by every refusal naming a missing one. Nothing of the
//! account, the Region or the request goes into it (`SystemId` is "System ID for
//! cross-account use without exposing account structure"), and it is minted fresh on every
//! create, so two systems never share one — not even a system created under a name a
//! deleted system used.
//!
//! The suites are TABLES over what the rule generalises over — the name the create supplied
//! (both modelled length bounds, each character class the pattern admits, case), how many
//! creates happen and how their names relate, and the Region the ARN is minted in — not one
//! recorded request. Every row also drives the identifier back through the readers that
//! resolve a system, so the stored id and the ARN that carries it stay in agreement.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The account every emulated ARN carries.
const ACCOUNT: &str = "000000000000";

/// How many characters a minted identifier of this service carries, and the alphabet it is
/// drawn from: the lower-case alphanumerics.
///
/// SOURCE: the recorded identifier class of this service's minted ids — the service ARN's
/// resource segment is `service/<name>:[a-z0-9]{6}` — which a system's own id is one token
/// of; `SystemId` itself only constrains `@length 1..255` / `^\S{1,255}$`
/// (`smithy_query(query="shape", shape="SystemId")`), which a six-character token satisfies.
const MINTED_ID_LEN: usize = 6;

/// `SystemId`'s modelled ceiling, which every minted id must stay within.
const SYSTEM_ID_MAX_LENGTH: usize = 255;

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

/// Create a system named `name` in `scope_region`; answer its `systemArn` and its `systemId`.
async fn create_named(
    router: &MultiServiceRouter,
    case: &str,
    scope_region: &str,
    name: &str,
) -> (String, String) {
    let (status, body) = call(
        router,
        scope_region,
        "POST",
        "/v2/create-system",
        Some(json!({"name": name})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: creating {name} expected 200, got {status} {body:?}"
    );
    let system = &body["system"];
    let system_arn = system["systemArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no system.systemArn in {body:?}"))
        .to_string();
    let system_id = system["systemId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no system.systemId in {body:?}"))
        .to_string();
    (system_arn, system_id)
}

/// The resource segment of `arn`: everything after the fifth `:`, colons included.
fn resource_segment<'a>(case: &str, arn: &'a str) -> &'a str {
    arn.splitn(6, ':')
        .nth(5)
        .unwrap_or_else(|| panic!("case {case:?}: {arn:?} carries no resource segment"))
}

/// Assert the identifier is a minted short id and that the ARN carries exactly it, in
/// `region`.
fn assert_minted_id(case: &str, system_arn: &str, system_id: &str, region: &str) {
    assert_eq!(
        system_id.chars().count(),
        MINTED_ID_LEN,
        "case {case:?}: expected a {MINTED_ID_LEN}-character minted id, got {system_id:?}"
    );
    assert!(
        system_id
            .chars()
            .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase()),
        "case {case:?}: expected a lower-case alphanumeric minted id, got {system_id:?}"
    );
    // The modelled constraints the id has to satisfy whatever else it carries.
    assert!(
        !system_id.is_empty()
            && system_id.chars().count() <= SYSTEM_ID_MAX_LENGTH
            && system_id.chars().all(|c| !c.is_whitespace()),
        "case {case:?}: expected an id within SystemId's len 1..{SYSTEM_ID_MAX_LENGTH} and \
         ^\\S{{1,255}}$, got {system_id:?}"
    );
    // The ARN carries that same id after the `system/` qualifier, and nothing else.
    assert_eq!(
        resource_segment(case, system_arn),
        format!("system/{system_id}"),
        "case {case:?}: expected the ARN to carry the systemId {system_id:?}, got {system_arn:?}"
    );
    assert_eq!(
        system_arn,
        format!("arn:aws:resiliencehub:{region}:{ACCOUNT}:system/{system_id}"),
        "case {case:?}: unexpected ARN {system_arn:?}"
    );
}

/// RULE applied over the class of names `EntityName` admits (`@length 2..60`, `@pattern
/// ^[A-Za-z0-9][A-Za-z0-9_\-]{1,59}$`, from
/// `smithy_query(query="shape", shape="EntityName")`): the rows differ along length (both
/// published bounds), character class (digits, `_`, `-`), case, and whether the name itself
/// repeats the ARN's resource token — the minted id has the same form whatever the create
/// was called, and the create's own members read back unchanged beside it.
#[tokio::test]
async fn a_created_system_reports_a_minted_short_id() {
    let router = emulator();
    let sixty_character_name = "n".repeat(60);
    let names = [
        ("the 2-character lower bound", "ab".to_string()),
        ("the 60-character upper bound", sixty_character_name),
        ("a name starting with a digit", "9lives-sys".to_string()),
        ("underscores and hyphens", "my_system-name_1".to_string()),
        ("mixed case", "MixedCase-System".to_string()),
        ("the resource token as the name", "system".to_string()),
        ("a name that looks like an id", "sys-abc123".to_string()),
    ];

    for (case, name) in names {
        let (system_arn, system_id) = create_named(&router, case, "us-east-1", &name).await;
        assert_minted_id(case, &system_arn, &system_id, "us-east-1");

        // The identifiers a create minted are the ones a read of the system answers from,
        // unchanged: reading a system mints nothing.
        let (status, read) = call(
            &router,
            "us-east-1",
            "GET",
            &format!("/v2/get-system?systemArn={system_arn}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a minted ARN must be readable, got {status} {read:?}"
        );
        assert_eq!(
            read["system"]["systemId"].as_str(),
            Some(system_id.as_str()),
            "case {case:?}: expected the stored systemId {system_id}, got {:?}",
            read["system"]["systemId"]
        );
        assert_eq!(
            read["system"]["name"].as_str(),
            Some(name.as_str()),
            "case {case:?}: expected the stored name {name}, got {:?}",
            read["system"]["name"]
        );
    }
}

/// RULE: the id is minted FRESH on every create, so no two systems share one — including a
/// system created under a name a deleted system used, which proves no part of the id is
/// derived from the request.
///
/// The rows differ along how the names relate: distinct names, and the same name re-used
/// after a delete.
#[tokio::test]
async fn every_system_create_mints_a_fresh_id() {
    let router = emulator();
    let case = "distinct names";
    let mut minted = Vec::new();
    for index in 0..6 {
        let name = format!("fresh-sys-{index}");
        let (system_arn, system_id) = create_named(&router, case, "us-east-1", &name).await;
        assert_minted_id(case, &system_arn, &system_id, "us-east-1");
        minted.push(system_id);
    }
    let mut unique = minted.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(
        unique.len(),
        minted.len(),
        "case {case:?}: expected {} distinct systemIds, got {minted:?}",
        minted.len()
    );

    // The same name, re-used after the system that held it is gone: a NEW system, so a newly
    // minted id.
    let case = "a name re-used after a delete";
    let reused = "reused-sys";
    let (first_arn, first_id) = create_named(&router, case, "us-east-1", reused).await;
    assert_minted_id(case, &first_arn, &first_id, "us-east-1");
    let (status, deleted) = call(
        &router,
        "us-east-1",
        "POST",
        "/v2/delete-system",
        Some(json!({"systemArn": first_arn})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: deleting {first_arn} expected 200, got {status} {deleted:?}"
    );
    let (second_arn, second_id) = create_named(&router, case, "us-east-1", reused).await;
    assert_minted_id(case, &second_arn, &second_id, "us-east-1");
    assert_ne!(
        first_id, second_id,
        "case {case:?}: expected a freshly minted id, got {first_id} twice"
    );
    assert_ne!(
        first_arn, second_arn,
        "case {case:?}: expected a different ARN for the second system, got {second_arn}"
    );
}

/// RULE: the minted ARN carries the Region the request's credential scope names, and the id
/// is minted the same way in every Region form — none of the Region goes into the id itself.
#[tokio::test]
async fn a_minted_system_arn_carries_the_id_in_every_region() {
    // Each row is a Region of `AwsRegion`'s modelled form (from
    // `smithy_query(query="shape", shape="AwsRegion")`): a plain one, a second plain one, a
    // `gov` one and an `iso` one.
    let regions = ["us-east-1", "eu-west-3", "us-gov-east-1", "us-iso-east-1"];
    for region in regions {
        let router = emulator();
        let name = "regional-sys";
        let (system_arn, system_id) = create_named(&router, region, region, name).await;
        assert_minted_id(region, &system_arn, &system_id, region);
    }
}

/// RULE: every path that resolves a system resolves the ARN the create minted, and every one
/// that NAMES the system names its minted id.
///
/// The rows are those paths: the read, the listing, the update, a service association, the
/// delete refused while that association stands, the delete itself, and the read AFTER the
/// delete, which reports the system gone by its own id.
#[tokio::test]
async fn the_minted_system_id_names_the_system_on_every_reader() {
    let router = emulator();
    let case = "a minted system id";
    let name = "resolvable-sys";
    let (system_arn, system_id) = create_named(&router, case, "us-east-1", name).await;
    assert_minted_id(case, &system_arn, &system_id, "us-east-1");

    let (status, read) = call(
        &router,
        "us-east-1",
        "GET",
        &format!("/v2/get-system?systemArn={system_arn}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetSystem expected 200, got {status} {read:?}"
    );

    let (status, listed) = call(&router, "us-east-1", "GET", "/v2/list-systems", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListSystems expected 200, got {status} {listed:?}"
    );
    let summaries = listed["systemSummaries"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no systemSummaries array in {listed:?}"));
    let summary_ids: Vec<&str> = summaries
        .iter()
        .filter_map(|summary| summary["systemId"].as_str())
        .collect();
    assert_eq!(
        summary_ids,
        vec![system_id.as_str()],
        "case {case:?}: expected the listing to report the minted systemId, got {summary_ids:?}"
    );

    let (status, updated) = call(
        &router,
        "us-east-1",
        "POST",
        "/v2/update-system",
        Some(json!({"systemArn": system_arn, "description": "resolved by its minted ARN"})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdateSystem expected 200, got {status} {updated:?}"
    );
    assert_eq!(
        updated["system"]["systemId"].as_str(),
        Some(system_id.as_str()),
        "case {case:?}: an update keeps the system's identity, got {:?}",
        updated["system"]["systemId"]
    );

    // A service's `associatedSystems` resolves the system by that same ARN.
    let (status, service) = call(
        &router,
        "us-east-1",
        "POST",
        "/v2/create-service",
        Some(json!({
            "name": "associating-svc",
            "regions": ["us-east-1"],
            "permissionModel": {"invokerRoleName": "ResilienceHubRole"},
            "associatedSystems": [{"systemArn": system_arn}],
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateService must resolve the association, got {status} {service:?}"
    );
    let associated = service["service"]["associatedSystems"][0]["systemArn"].as_str();
    assert_eq!(
        associated,
        Some(system_arn.as_str()),
        "case {case:?}: expected the association to name {system_arn}, got {associated:?}"
    );
    let service_arn = service["service"]["serviceArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no serviceArn in {service:?}"))
        .to_string();

    // The system is in use while that service holds it, and the refusal names the system by
    // its own id.
    let (status, refused) = call(
        &router,
        "us-east-1",
        "POST",
        "/v2/delete-system",
        Some(json!({"systemArn": system_arn})),
    )
    .await;
    assert_eq!(
        status, 409,
        "case {case:?}: a system in use cannot be deleted, got {status} {refused:?}"
    );
    assert_eq!(
        refused["message"].as_str(),
        Some(format!("Cannot delete system with associated services: {system_id}").as_str()),
        "case {case:?}: expected the refusal to name the systemId, got {:?}",
        refused["message"]
    );

    let (status, released) = call(
        &router,
        "us-east-1",
        "POST",
        "/v2/delete-service",
        Some(json!({"serviceArn": service_arn})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: releasing the association expected 200, got {status} {released:?}"
    );

    let (status, deleted) = call(
        &router,
        "us-east-1",
        "POST",
        "/v2/delete-system",
        Some(json!({"systemArn": system_arn})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteSystem expected 200, got {status} {deleted:?}"
    );
    assert_eq!(
        deleted["systemArn"].as_str(),
        Some(system_arn.as_str()),
        "case {case:?}: a delete answers the ARN it removed, got {:?}",
        deleted["systemArn"]
    );

    let (status, gone) = call(
        &router,
        "us-east-1",
        "GET",
        &format!("/v2/get-system?systemArn={system_arn}"),
        None,
    )
    .await;
    assert_eq!(
        status, 404,
        "case {case:?}: a deleted system is gone, got {status} {gone:?}"
    );
    // The refusal names the system's own identifier: the ARN's resource segment without the
    // `system/` qualifier, which is the minted id itself.
    assert_eq!(
        gone["message"].as_str(),
        Some(format!("System not found: {system_id}").as_str()),
        "case {case:?}: expected the refusal to name the systemId, got {:?}",
        gone["message"]
    );
    assert_eq!(
        gone["resourceId"].as_str(),
        Some(system_id.as_str()),
        "case {case:?}: expected resourceId {system_id}, got {:?}",
        gone["resourceId"]
    );
}
