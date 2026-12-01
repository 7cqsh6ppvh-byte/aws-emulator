// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for what a WRITE stores in an investigation group's
//! `isCloudTrailEventHistoryEnabled`, and therefore for what every later read of the
//! group reports about its access to CloudTrail change events.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`,
//! restJson1 serialization, the modelled-constraint walk and the handlers — so what is
//! asserted is what a signed AWS SDK request observes.
//!
//! The rule under test: a member whose own documentation states what the service does
//! when the request OMITS it is stored as that documented value by EVERY write, so the
//! two writers of such a member cannot disagree about what an omission means. On this
//! member both requests carry the sentence
//! (`smithy_query(query="doc",shape="UpdateInvestigationGroupRequest",member="isCloudTrailEventHistoryEnabled")`
//! and the same member of `CreateInvestigationGroupInput`): "Specify true to enable
//! CloudWatch investigations to have access to change events that are recorded by
//! CloudTrail. The default is true." So a create or an update naming the member stores
//! what it named, and one naming no `isCloudTrailEventHistoryEnabled` at all stores the
//! documented default — whatever the group carried before, and whatever else the same
//! request asked for.
//!
//! The members of these requests that document only what NAMING them does — `roleArn`
//! and `tagKeyBoundaries` here — are the other half of the rule, and are asserted to
//! survive an update that does not name them.
//!
//! An account holds one investigation group per Region, so each row signs for a Region
//! of its own.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_aiops_aiops::state::DEFAULT_CLOUD_TRAIL_EVENT_HISTORY_ENABLED;
use smithy_server_runtime::MultiServiceRouter;

/// A role ARN that satisfies the modelled `RoleArn` (len 20..2048, `^arn:.*$`).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AIOpsAssistantRole";

/// A second role ARN, so a row that replaces the role is distinguishable from the
/// created one.
const OTHER_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AIOpsAssistantRoleTwo";

/// The member every row is about.
const MEMBER: &str = "isCloudTrailEventHistoryEnabled";

/// Real AWS Regions the rows sign for, in order; past the list the names are synthetic
/// ones inside what a SigV4 credential scope admits (`[a-zA-Z0-9-]`).
const REGIONS: &[&str] = &[
    "us-west-2",
    "us-east-1",
    "us-east-2",
    "eu-central-1",
    "eu-west-1",
    "eu-west-2",
    "ap-southeast-1",
    "ap-northeast-1",
    "sa-east-1",
    "ca-central-1",
];

/// The Region slot `n` signs for; each row needs one of its own.
fn region(n: usize) -> String {
    REGIONS
        .get(n)
        .map_or_else(|| format!("region-{n:04}"), |name| (*name).to_string())
}

/// One emulator with an empty store, mounted exactly as the router mounts it.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_aiops_aiops::EmulatedService::new(
        engine,
    ));
    router
}

/// A request signed for `aiops` in `region`, the signal the router routes on and the
/// handlers read the Region and the caller principal from.
fn request(
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> http::Request<bytes::Bytes> {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("aiops.{region}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDAIOPSTEST/20260101/{region}/aiops/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        );
    let payload = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            bytes::Bytes::from(serde_json::to_vec(value).expect("serialize the request body"))
        }
        None => bytes::Bytes::new(),
    };
    builder.body(payload).expect("a well-formed test request")
}

/// Status and parsed body of one call. An empty body reads as `Value::Null`.
async fn call(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let response = router.dispatch(request(region, method, uri, body)).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    (status, parsed)
}

/// Percent-encode a value for use as a single `@httpLabel` path segment, which is what
/// an SDK does: a non-greedy label may not carry a raw `/`.
fn label(value: &str) -> String {
    value.replace('/', "%2F")
}

/// Create a group that must succeed, and answer its ARN.
async fn create_ok(router: &MultiServiceRouter, region: &str, body: &Value, case: &str) -> String {
    let (status, created) = call(router, region, "POST", "/investigationGroups", Some(body)).await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateInvestigationGroup, got {status} / {created:?}"
    );
    created
        .get("arn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the create carried no arn, got {created:?}"))
        .to_string()
}

/// `PATCH` a group with `patch`, asserting the update succeeded.
async fn update_ok(
    router: &MultiServiceRouter,
    region: &str,
    identifier: &str,
    patch: &Value,
    case: &str,
) {
    let (status, answer) = call(
        router,
        region,
        "PATCH",
        &format!("/investigationGroups/{}", label(identifier)),
        Some(patch),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from UpdateInvestigationGroup, got {status} / {answer:?}"
    );
}

/// The group a read reports.
async fn read_ok(
    router: &MultiServiceRouter,
    region: &str,
    identifier: &str,
    case: &str,
) -> Value {
    let (status, body) = call(
        router,
        region,
        "GET",
        &format!("/investigationGroups/{}", label(identifier)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetInvestigationGroup, got {status} / {body:?}"
    );
    body
}

/// The documented default, as the wire reports it.
fn documented_default() -> Value {
    json!(DEFAULT_CLOUD_TRAIL_EVENT_HISTORY_ENABLED)
}

/// What the member must read back as after a write carrying `body`: the value the
/// request named, or the documented default when it named none.
fn expected_after(body: &Value) -> Value {
    body.get(MEMBER).cloned().unwrap_or_else(documented_default)
}

/// The forms a group can be left in before an update: the member omitted at create (so
/// the documented default is stored) and each of the two values the boolean can take.
fn created_forms() -> Vec<(&'static str, Option<bool>)> {
    vec![
        ("created naming no isCloudTrailEventHistoryEnabled", None),
        ("created with the member true", Some(true)),
        ("created with the member false", Some(false)),
    ]
}

/// Update bodies spanning what the rule generalises over: the member absent with no
/// other member, absent beside another member, named with each of its two values, and
/// named beside other members.
fn patch_forms() -> Vec<(&'static str, Value)> {
    vec![
        ("patched with no member at all", json!({})),
        (
            "patched with another member only",
            json!({ "tagKeyBoundaries": ["Team"] }),
        ),
        (
            "patched with the member true",
            json!({ "isCloudTrailEventHistoryEnabled": true }),
        ),
        (
            "patched with the member false",
            json!({ "isCloudTrailEventHistoryEnabled": false }),
        ),
        (
            "patched with the member false beside another member",
            json!({
                "isCloudTrailEventHistoryEnabled": false,
                "tagKeyBoundaries": ["Team", "Env"],
            }),
        ),
        (
            "patched with the member true beside a replaced role",
            json!({ "isCloudTrailEventHistoryEnabled": true, "roleArn": OTHER_ROLE_ARN }),
        ),
    ]
}

/// A create stores the value the request named, and the documented default when the
/// request named none — which is what every later read of the group reports.
#[tokio::test]
async fn a_create_stores_the_documented_default_when_the_request_omits_the_member() {
    let router = emulator();
    for (index, (case, created)) in created_forms().into_iter().enumerate() {
        let region = region(index);
        let mut body = json!({ "name": "cloud-trail-default", "roleArn": ROLE_ARN });
        if let Some(created) = created {
            body[MEMBER] = json!(created);
        }
        let arn = create_ok(&router, &region, &body, case).await;

        let group = read_ok(&router, &region, &arn, case).await;
        let got = group.get(MEMBER);
        let want = expected_after(&body);
        assert_eq!(
            got,
            Some(&want),
            "case {case:?}: a create carrying {body} must store {MEMBER} {want}, got {got:?} \
             in {group:?}"
        );

        // Reporting the member does not change it.
        let again = read_ok(&router, &region, &arn, case).await;
        assert_eq!(
            again.get(MEMBER),
            Some(&want),
            "case {case:?}: a second read must report the same {MEMBER}, got {again:?}"
        );
    }
}

/// An update stores what the create would have stored for the same request: the value
/// the request named, and the documented default when it named none — whatever the group
/// carried before, and whatever else the request asked for. The members that document
/// only what naming them does survive an update that does not name them.
#[tokio::test]
async fn an_update_stores_the_value_the_create_would_store() {
    let router = emulator();
    let mut slot = 0usize;
    for (created_case, created) in created_forms() {
        for (patch_case, patch) in patch_forms() {
            let case = format!("{created_case}, {patch_case}");
            let region = region(slot);
            slot += 1;

            let mut body = json!({ "name": "cloud-trail-default", "roleArn": ROLE_ARN });
            if let Some(created) = created {
                body[MEMBER] = json!(created);
            }
            let arn = create_ok(&router, &region, &body, &case).await;
            let before = read_ok(&router, &region, &arn, &case).await;

            update_ok(&router, &region, &arn, &patch, &case).await;

            let after = read_ok(&router, &region, &arn, &case).await;
            let got = after.get(MEMBER);
            let want = expected_after(&patch);
            assert_eq!(
                got,
                Some(&want),
                "case {case:?}: an update carrying {patch} must store {MEMBER} {want}, \
                 got {got:?} in {after:?}"
            );

            // The stored member is always a boolean a reader can act on, never absent.
            assert!(
                got.is_some_and(Value::is_boolean),
                "case {case:?}: the stored {MEMBER} must be a boolean, got {got:?}"
            );

            // A member that documents only what naming it does keeps the stored value
            // when the request does not name it.
            for member in ["roleArn", "tagKeyBoundaries"] {
                if patch.get(member).is_none() {
                    assert_eq!(
                        after.get(member),
                        before.get(member),
                        "case {case:?}: {member} documents no omission default, so an \
                         update that does not name it must leave it at {:?}, got {:?}",
                        before.get(member),
                        after.get(member)
                    );
                }
            }

            // And the write is settled: a second read reports the same value, and a
            // repeat of the same update stores the same value again.
            let again = read_ok(&router, &region, &arn, &case).await;
            assert_eq!(
                again.get(MEMBER),
                Some(&want),
                "case {case:?}: a second read must report the same {MEMBER}, got {again:?}"
            );
            update_ok(&router, &region, &arn, &patch, &case).await;
            let repeated = read_ok(&router, &region, &arn, &case).await;
            assert_eq!(
                repeated.get(MEMBER),
                Some(&want),
                "case {case:?}: repeating the same update must store {MEMBER} {want} again, \
                 got {repeated:?}"
            );
        }
    }
}
