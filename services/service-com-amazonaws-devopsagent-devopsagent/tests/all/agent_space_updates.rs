// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `UpdateAgentSpace` and for the identifier
//! `CreateAgentSpace` mints.
//!
//! The rules under test:
//!
//! 1. `UpdateAgentSpace` is a PATCH: every member the request names is persisted on the
//!    stored space and reported by it and by every later read, every member it leaves
//!    out keeps the value it had, and the space's `updatedAt` moves to the instant of a
//!    change while its `createdAt` never moves. A request that names nothing changes
//!    nothing, `updatedAt` included.
//! 2. An `agentSpaceId` is minted as a bare lowercase UUID — the canonical `8-4-4-4-12`
//!    hexadecimal text — and no two spaces of one account share one.
//!
//! Every case drives the service through the same router the emulator serves, so the
//! routes, status codes, protocol envelope and state are all exercised.

use std::collections::BTreeSet;
use std::sync::Arc;

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::agent_space_not_found::agent_space_expected_message;

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which is
/// how the router resolves which service claims a request. Signature verification is
/// switched off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

/// The hexadecimal digits each dash-separated group of a canonical UUID carries, which
/// is the form AWS mints an `agentSpaceId` in.
const UUID_GROUP_LENGTHS: [usize; 5] = [8, 4, 4, 4, 12];

/// One emulator: a single shared engine behind the production router.
fn new_router() -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_devopsagent_devopsagent::EmulatedService::new(Arc::new(
            engine::InMemoryEngine::new(),
        )),
    );
    router
}

/// Send one request and return its status and parsed body (`Value::Null` for an empty
/// body).
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .as_ref()
        .map(|b| Bytes::from(serde_json::to_vec(b).expect("serialize request body")))
        .unwrap_or_default();
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "aidevops.us-west-2.amazonaws.com")
        .header("authorization", AUTHORIZATION);
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("build request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            panic!(
                "response body is not JSON ({e}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// The wire error code (`__type`) of an error response.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// `CreateAgentSpace`, asserted to succeed, returning the created `agentSpace`.
async fn create_space(router: &MultiServiceRouter, case: &str, body: Value) -> Value {
    let (status, created) = call(router, "POST", "/v1/agentspaces", Some(body)).await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateAgentSpace, got {status}: {created}"
    );
    created["agentSpace"].clone()
}

/// `GetAgentSpace`, asserted to succeed, returning the reported `agentSpace`.
async fn get_space(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, read) = call(router, "GET", &format!("/v1/agentspaces/{id}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetAgentSpace, got {status}: {read}"
    );
    read["agentSpace"].clone()
}

/// The instant a `date-time` member of a reported space names.
fn instant(case: &str, space: &Value, member: &str) -> DateTime {
    let text = space[member].as_str().unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected {member} as a date-time string, got {:?}",
            space[member]
        )
    });
    DateTime::from_str(text, Format::DateTime).unwrap_or_else(|error| {
        panic!("case {case:?}: {member}={text:?} is not an RFC 3339 date-time: {error}")
    })
}

/// Whether `value` is the canonical lowercase UUID text an `agentSpaceId` is minted as.
fn is_lowercase_uuid(value: &str) -> bool {
    let mut groups = value.split('-');
    for length in UUID_GROUP_LENGTHS {
        let Some(group) = groups.next() else {
            return false;
        };
        let lowercase_hex = group
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        if group.len() != length || !lowercase_hex {
            return false;
        }
    }
    groups.next().is_none()
}

/// The configuration every update row starts from, so each row can assert that what it
/// did not name is unchanged.
fn initial_body(name: &str) -> Value {
    json!({
        "name": name,
        "description": "the description the create set",
        "locale": "en-US",
        "preferences": {"elevatedActionsEnabled": true},
        "awsSourceMode": "standalone",
    })
}

/// RULE 1: each member an update names is stored and reported, each member it leaves out
/// keeps its value, and `updatedAt` moves while `createdAt` does not.
///
/// Rows span the members `UpdateAgentSpace` accepts — one each, the whole set at once,
/// a `preferences` map that replaces the configured set, and the request that names
/// nothing.
#[tokio::test]
async fn an_update_stores_what_it_names_and_leaves_the_rest() {
    let router = new_router();

    // Each row: the patch it sends, and what the space must report for every member
    // afterwards (the create's value where the patch named none).
    let rows: Vec<(&str, Value, Value)> = vec![
        (
            "description only",
            json!({"description": "the description the update set"}),
            json!({
                "description": "the description the update set",
                "locale": "en-US",
                "preferences": {"elevatedActionsEnabled": true},
                "awsSourceMode": "standalone",
            }),
        ),
        (
            "name only",
            json!({"name": "renamed-by-the-update"}),
            json!({
                "name": "renamed-by-the-update",
                "description": "the description the create set",
                "locale": "en-US",
                "preferences": {"elevatedActionsEnabled": true},
                "awsSourceMode": "standalone",
            }),
        ),
        (
            "locale only",
            json!({"locale": "fr-CA"}),
            json!({
                "description": "the description the create set",
                "locale": "fr-CA",
                "preferences": {"elevatedActionsEnabled": true},
                "awsSourceMode": "standalone",
            }),
        ),
        (
            "preferences replaced by the other value",
            json!({"preferences": {"elevatedActionsEnabled": false}}),
            json!({
                "description": "the description the create set",
                "locale": "en-US",
                "preferences": {"elevatedActionsEnabled": false},
                "awsSourceMode": "standalone",
            }),
        ),
        (
            "preferences replaced by the empty set",
            json!({"preferences": {}}),
            json!({
                "description": "the description the create set",
                "locale": "en-US",
                "preferences": Value::Null,
                "awsSourceMode": "standalone",
            }),
        ),
        (
            "the source mode switched to the organization one",
            json!({"awsSourceMode": "organization"}),
            json!({
                "description": "the description the create set",
                "locale": "en-US",
                "preferences": {"elevatedActionsEnabled": true},
                "awsSourceMode": "organization",
            }),
        ),
        (
            "every member at once",
            json!({
                "name": "wholly-updated",
                "description": "wholly new prose",
                "locale": "de-DE",
                "preferences": {"elevatedActionsEnabled": false},
                "awsSourceMode": "organization",
            }),
            json!({
                "name": "wholly-updated",
                "description": "wholly new prose",
                "locale": "de-DE",
                "preferences": {"elevatedActionsEnabled": false},
                "awsSourceMode": "organization",
            }),
        ),
    ];

    for (case, patch, expected) in rows {
        let created = create_space(&router, case, initial_body("update-subject")).await;
        let id = created["agentSpaceId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no agentSpaceId in {created}"))
            .to_string();
        let created_at = instant(case, &created, "createdAt");

        let (status, answered) = call(
            &router,
            "PATCH",
            &format!("/v1/agentspaces/{id}"),
            Some(patch),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from UpdateAgentSpace, got {status}: {answered}"
        );
        let updated = answered["agentSpace"].clone();

        // What the update answered and what a later read reports are the same resource.
        let read = get_space(&router, case, &id).await;
        assert_eq!(
            read, updated,
            "case {case:?}: the read reports {read}, not what the update answered \
             ({updated})"
        );

        for (member, value) in expected.as_object().expect("the expectation is an object") {
            assert_eq!(
                &read[member.as_str()], value,
                "case {case:?}: {member} is {:?} after the update, not {value:?}",
                read[member.as_str()]
            );
        }
        assert_eq!(
            read["agentSpaceId"].as_str(),
            Some(id.as_str()),
            "case {case:?}: the update moved the identifier to {:?}",
            read["agentSpaceId"]
        );
        assert_eq!(
            instant(case, &read, "createdAt"),
            created_at,
            "case {case:?}: the update moved createdAt to {:?} from {created_at:?}",
            read["createdAt"]
        );
        let updated_at = instant(case, &read, "updatedAt");
        assert!(
            updated_at > created_at,
            "case {case:?}: a space the update changed reports updatedAt {updated_at:?}, \
             which is not later than its createdAt {created_at:?}"
        );
    }
}

/// RULE 1, the request that changes nothing: an update naming no member leaves the space
/// exactly as it was, `updatedAt` included.
#[tokio::test]
async fn an_update_that_names_nothing_changes_nothing() {
    let router = new_router();
    let case = "an empty patch";
    let created = create_space(&router, case, initial_body("untouched")).await;
    let id = created["agentSpaceId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no agentSpaceId in {created}"))
        .to_string();

    let (status, answered) = call(
        &router,
        "PATCH",
        &format!("/v1/agentspaces/{id}"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from UpdateAgentSpace, got {status}: {answered}"
    );
    assert_eq!(
        answered["agentSpace"], created,
        "case {case:?}: an update that named nothing reports {:?}, not the space as \
         created ({created})",
        answered["agentSpace"]
    );
    assert_eq!(
        get_space(&router, case, &id).await,
        created,
        "case {case:?}: an update that named nothing changed the stored space"
    );
}

/// RULE 1, refusals: an update naming a space that does not exist is refused as a
/// missing resource, and one naming a preference key the service does not recognise is
/// refused as invalid input.
#[tokio::test]
async fn an_update_is_refused_for_an_unknown_space_or_preference_key() {
    let router = new_router();
    let created = create_space(&router, "refusals", initial_body("refusal-subject")).await;
    let id = created["agentSpaceId"]
        .as_str()
        .expect("the created space has an id")
        .to_string();

    // Rows: identifiers inside the modelled `^[a-zA-Z0-9-]{1,64}$` that name no space —
    // a bare word, and a UUID of the minted form that was never handed out.
    for absent in ["does-not-exist", "00000000-0000-4000-8000-000000000000"] {
        let (status, body) = call(
            &router,
            "PATCH",
            &format!("/v1/agentspaces/{absent}"),
            Some(json!({"description": "no space to put this on"})),
        )
        .await;
        assert_eq!(
            status, 404,
            "case {absent:?}: expected 404 for an agentSpaceId naming no space, got \
             {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {absent:?}: got {body}"
        );
        assert_eq!(
            body["message"].as_str(),
            Some(agent_space_expected_message(absent).as_str()),
            "case {absent:?}: got {body}"
        );
    }

    let (status, body) = call(
        &router,
        "PATCH",
        &format!("/v1/agentspaces/{id}"),
        Some(json!({"preferences": {"notAPreference": true}})),
    )
    .await;
    assert_eq!(
        status, 400,
        "case an unrecognized preference key: expected 400, got {status}: {body}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "case an unrecognized preference key: got {body}"
    );
    assert_eq!(
        get_space(&router, "an unrecognized preference key", &id).await,
        created,
        "case an unrecognized preference key: the refused update changed the space"
    );
}

/// RULE 2: every minted `agentSpaceId` is a bare lowercase UUID, no two agree, and each
/// one resolves to the space it was minted for.
#[tokio::test]
async fn a_minted_agent_space_id_is_a_lowercase_uuid() {
    let router = new_router();
    let mut minted: BTreeSet<String> = BTreeSet::new();

    // Rows differ along what the create names, since the identifier's form is the
    // service's own and not a function of the request.
    let rows: Vec<(&str, Value)> = vec![
        ("name only", json!({"name": "uuid-minimal"})),
        (
            "named twice over, same name",
            json!({"name": "uuid-minimal"}),
        ),
        (
            "fully configured",
            json!({
                "name": "uuid-configured",
                "description": "configured",
                "locale": "en-GB",
                "preferences": {"elevatedActionsEnabled": true},
                "awsSourceMode": "organization",
                "tags": {"team": "ops"},
            }),
        ),
        (
            "a single-character name",
            json!({"name": "u"}),
        ),
        (
            "a name of punctuation",
            json!({"name": "...!"}),
        ),
    ];

    for (case, body) in rows {
        let created = create_space(&router, case, body).await;
        let id = created["agentSpaceId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no agentSpaceId in {created}"))
            .to_string();
        assert!(
            is_lowercase_uuid(&id),
            "case {case:?}: expected a 36-character lowercase UUID agentSpaceId, got \
             {id:?}"
        );
        assert_eq!(
            id.chars().count(),
            36,
            "case {case:?}: a canonical UUID is 36 characters, got {id:?}"
        );
        assert!(
            minted.insert(id.clone()),
            "case {case:?}: the identifier {id:?} was handed out twice"
        );

        let read = get_space(&router, case, &id).await;
        assert_eq!(
            read["agentSpaceId"].as_str(),
            Some(id.as_str()),
            "case {case:?}: the identifier resolved to {:?}",
            read["agentSpaceId"]
        );
    }
}
