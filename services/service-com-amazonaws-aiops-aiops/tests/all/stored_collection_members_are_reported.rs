// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for ONE rule about the collection members of an
//! investigation group: a member a write supplied is part of the group's stored
//! configuration whatever its size, so `GetInvestigationGroup` reports it back exactly
//! as it was given — the empty collection included — and a member is absent from a
//! read only while no write ever supplied one and the service documents no value for
//! the omission.
//!
//! The members this covers are every collection member the write paths accept and the
//! reader reports
//! (`smithy_query(query="operation",operation="GetInvestigationGroup")`):
//! `tagKeyBoundaries` (a list of tag keys), `chatbotNotificationChannel` (a map of SNS
//! topic ARN to 1..5 chat configuration ARNs) and `crossAccountConfigurations`
//! (`@length` 0..25, each entry naming a source role in another account). Rows differ
//! along the member, along the collection's size (empty, one entry, several) and along
//! the path that supplied it (the create and the update), and each read-back is
//! compared against the value the request sent.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The canonical emulator account (`engine::EMULATOR_ACCOUNT_ID`): the account every
/// group ARN carries, and the one a cross-account source role may NOT name.
const ACCOUNT: &str = "000000000000";

/// An account other than the investigation account, for the cross-account rows.
const FOREIGN_ACCOUNT: &str = "111122223333";

/// A role ARN satisfying the modelled `RoleArn` (length 20..2048, `^arn:.*$`).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AIOpsAssistantRole";

/// The Region these cases sign for.
const REGION: &str = "us-west-2";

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

/// A request signed for `aiops` in [`REGION`] — the signal the router routes on and the
/// handlers read the Region and the caller principal from.
fn request(method: &str, uri: &str, body: Option<&Value>) -> http::Request<bytes::Bytes> {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("aiops.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDAIOPSTEST/20260101/{REGION}/aiops/aws4_request, \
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
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let response = router.dispatch(request(method, uri, body)).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    (status, parsed)
}

/// Percent-encode a value for use as one non-greedy `@httpLabel` path segment, which is
/// what an SDK does.
fn label(value: &str) -> String {
    value.replace('/', "%2F")
}

/// Create a group that must succeed, and answer its ARN.
async fn create_ok(router: &MultiServiceRouter, case: &str, body: &Value) -> String {
    let (status, created) = call(router, "POST", "/investigationGroups", Some(body)).await;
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

/// Read a group back, asserting the read itself succeeded.
async fn get_ok(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let (status, body) = call(
        router,
        "GET",
        &format!("/investigationGroups/{}", label(arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetInvestigationGroup, got {status} / {body:?}"
    );
    body
}

/// Patch a group, asserting the update itself succeeded.
async fn update_ok(router: &MultiServiceRouter, case: &str, arn: &str, patch: &Value) {
    let (status, answer) = call(
        router,
        "PATCH",
        &format!("/investigationGroups/{}", label(arn)),
        Some(patch),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from UpdateInvestigationGroup, got {status} / {answer:?}"
    );
}

/// Delete a group, freeing the Region's one slot for the next row.
async fn delete_ok(router: &MultiServiceRouter, case: &str, arn: &str) {
    let (status, answer) = call(
        router,
        "DELETE",
        &format!("/investigationGroups/{}", label(arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from DeleteInvestigationGroup, got {status} / {answer:?}"
    );
}

/// One collection member, with the forms its own shape admits.
struct Member {
    /// The wire name, on the write paths and on the read alike.
    name: &'static str,
    /// The empty collection — `[]` for a list, `{}` for the map.
    empty: Value,
    /// A collection carrying exactly one entry.
    one: Value,
    /// A collection carrying several entries.
    many: Value,
}

/// Every collection member the write paths accept and `GetInvestigationGroup` reports.
///
/// The entries satisfy each member's own modelled shape
/// (`smithy_query(query="shape",shape="TagKeyBoundaries,ChatbotNotificationChannel,CrossAccountConfigurations")`):
/// a tag key matches `^([\p{L}\p{Z}\p{N}_.:/=+\-@]+)$`, a channel maps an SNS topic ARN
/// to a list of 1..5 chat configuration ARNs, and a cross-account entry's
/// `sourceRoleArn` names an account other than the investigation account.
fn members() -> Vec<Member> {
    let topic = |n: u32| format!("arn:aws:sns:{REGION}:{ACCOUNT}:aiops-topic-{n}");
    let chat = |n: u32| format!("arn:aws:chatbot::{ACCOUNT}:chat-configuration/slack-channel/c{n}");
    let source_role = |n: u32| format!("arn:aws:iam::{FOREIGN_ACCOUNT}:role/Source{n}");
    vec![
        Member {
            name: "tagKeyBoundaries",
            empty: json!([]),
            one: json!(["Service"]),
            many: json!(["Service", "Team", "cost-centre:42"]),
        },
        Member {
            name: "chatbotNotificationChannel",
            empty: json!({}),
            one: json!({ topic(1): [chat(1)] }),
            many: json!({ topic(1): [chat(1), chat(2)], topic(2): [chat(3)] }),
        },
        Member {
            name: "crossAccountConfigurations",
            empty: json!([]),
            one: json!([{ "sourceRoleArn": source_role(1) }]),
            many: json!([
                { "sourceRoleArn": source_role(1) },
                { "sourceRoleArn": source_role(2) },
                { "sourceRoleArn": source_role(3) },
            ]),
        },
    ]
}

/// A create that supplies a collection member stores it as given, so the read reports
/// exactly that collection — the empty one included — while the members the same
/// request never carried stay absent.
#[tokio::test]
async fn a_created_collection_member_is_reported_exactly_as_the_request_gave_it() {
    let router = emulator();

    for member in members() {
        for (form, value) in [
            ("the empty collection", &member.empty),
            ("one entry", &member.one),
            ("several entries", &member.many),
        ] {
            let case = format!("{} created with {form}", member.name);
            let arn = create_ok(
                &router,
                &case,
                &json!({
                    "name": "collection-member",
                    "roleArn": ROLE_ARN,
                    member.name: value,
                }),
            )
            .await;

            let body = get_ok(&router, &case, &arn).await;
            assert_eq!(
                body.get(member.name),
                Some(value),
                "case {case:?}: expected {} reported as {value}, got {body:?}",
                member.name
            );

            // The members this request never carried have no stored value and no
            // documented default, so nobody reports them.
            for other in members().iter().filter(|other| other.name != member.name) {
                assert!(
                    body.get(other.name).is_none(),
                    "case {case:?}: {} was never set, so it must be absent, got {body:?}",
                    other.name
                );
            }

            delete_ok(&router, &case, &arn).await;
        }
    }
}

/// An update that supplies a collection member replaces the stored one with exactly
/// what it sent, so clearing a member leaves it reported as the empty collection rather
/// than absent; a later update that omits the member keeps that stored empty value, and
/// one that supplies entries again reports them.
#[tokio::test]
async fn clearing_a_collection_member_reports_it_as_empty_not_absent() {
    let router = emulator();

    for member in members() {
        let case = format!("{} cleared by an update", member.name);
        let arn = create_ok(
            &router,
            &case,
            &json!({
                "name": "cleared-member",
                "roleArn": ROLE_ARN,
                member.name: &member.many,
            }),
        )
        .await;

        // Every step: the patch to send, and the collection the read must report after
        // it. The omitting patch names another member, so the update does something and
        // the stored collection is what is under test.
        let steps = [
            ("cleared", json!({ member.name: &member.empty }), &member.empty),
            (
                "left alone by an update naming another member",
                json!({ "isCloudTrailEventHistoryEnabled": false }),
                &member.empty,
            ),
            ("configured again", json!({ member.name: &member.one }), &member.one),
            (
                "cleared a second time",
                json!({ member.name: &member.empty }),
                &member.empty,
            ),
        ];
        for (step, patch, want) in &steps {
            let case = format!("{case}, {step}");
            update_ok(&router, &case, &arn, patch).await;
            let body = get_ok(&router, &case, &arn).await;
            assert_eq!(
                body.get(member.name),
                Some(*want),
                "case {case:?}: expected {} reported as {want}, got {body:?}",
                member.name
            );
        }

        delete_ok(&router, &case, &arn).await;
    }
}

/// A member no write ever supplied stays absent from the read, whatever else the writes
/// did: an update that names other members does not materialise a value for it, so a
/// caller can tell "never configured" from "configured as empty".
#[tokio::test]
async fn a_collection_member_no_write_supplied_stays_absent() {
    let router = emulator();
    let case = "a group whose collection members were never set";
    let arn = create_ok(
        &router,
        case,
        &json!({ "name": "never-set", "roleArn": ROLE_ARN }),
    )
    .await;

    for (step, patch) in [
        ("after the create", None),
        ("after an update naming no member", Some(json!({}))),
        (
            "after an update naming another member",
            Some(json!({ "roleArn": "arn:aws:iam::000000000000:role/OtherAIOpsRole" })),
        ),
    ] {
        let case = format!("{case}, {step}");
        if let Some(patch) = patch {
            update_ok(&router, &case, &arn, &patch).await;
        }
        let body = get_ok(&router, &case, &arn).await;
        for member in members() {
            assert!(
                body.get(member.name).is_none(),
                "case {case:?}: {} was never set, so it must be absent, got {body:?}",
                member.name
            );
        }
    }
}
