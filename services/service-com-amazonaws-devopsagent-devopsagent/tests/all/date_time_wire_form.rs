// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the wire FORM this service puts a timestamp member on.
//!
//! The rule under test: a `Timestamp` member whose model declares
//! `@timestampFormat("date-time")` — on the member or on the shape it targets — crosses
//! the restJson1 wire as an RFC 3339 / ISO-8601 STRING naming the stored instant, rather
//! than as the protocol's default epoch-seconds number. Two reads of one resource render
//! the same instant the same way.
//!
//! It is asserted twice: on the CATALOG the service hands the protocol seam, which is
//! re-derived here from the model file itself so a member the model declares and the
//! service does not name fails this suite, and end to end over the responses of every
//! implemented operation that carries such a member. (The RESOLUTION of a member that
//! declares no format is a different rule, pinned beside the asset plane it belongs to.)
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

use service_com_amazonaws_devopsagent_devopsagent::ops::types::timestamp_format_wire::DATE_TIME_MEMBERS;

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which is
/// how the router resolves which service claims a request. Signature verification is
/// switched off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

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

/// This crate's Smithy model, as the one source of which members declare which timestamp
/// format. Read here rather than transcribed, so the catalog under test is the model's own.
const MODEL: &str = include_str!("../../smithy-model/com-amazonaws-devopsagent-devopsagent.json");

/// Every timestamp member this model declares, as `(member id, the format it declares or
/// `None`)` — derived from the model file itself.
///
/// A member's format is the one its own `@timestampFormat` trait names, or, when it names
/// none, the one the timestamp SHAPE it targets names — which is how this model declares
/// the backlog plane's instants (`BackLogTimestamp`) and the usage report's (`DateTime`).
fn modelled_timestamp_members() -> Vec<(String, Option<String>)> {
    let model: Value = serde_json::from_str(MODEL).expect("the crate's Smithy model parses");
    let shapes = model["shapes"]
        .as_object()
        .expect("the model declares shapes")
        .clone();
    let declared_format = |shape: &Value| -> Option<String> {
        shape
            .get("traits")
            .and_then(|traits| traits.get("smithy.api#timestampFormat"))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let mut members = Vec::new();
    for (shape_id, shape) in &shapes {
        let Some(declared) = shape.get("members").and_then(Value::as_object) else {
            continue;
        };
        for (member, definition) in declared {
            let target = definition["target"].as_str().unwrap_or_default();
            let target_shape = shapes.get(target);
            let targets_timestamp = target == "smithy.api#Timestamp"
                || target_shape.is_some_and(|target| target["type"] == "timestamp");
            if !targets_timestamp {
                continue;
            }
            let format = declared_format(definition)
                .or_else(|| target_shape.and_then(declared_format));
            members.push((format!("{shape_id}${member}"), format));
        }
    }
    members
}

/// RULE's catalog: the service hands the protocol seam exactly the members its model
/// declares `date-time` on, and names none of the members it declares no format on.
#[test]
fn the_service_names_exactly_the_date_time_members_its_model_declares() {
    let members = modelled_timestamp_members();
    assert!(
        members.len() > DATE_TIME_MEMBERS.len(),
        "case \"the model\": this model declares timestamp members of both kinds, so it \
         must carry more than the date-time ones, found {} in all",
        members.len()
    );

    let declared_date_time: BTreeSet<&str> = members
        .iter()
        .filter(|(_, format)| format.as_deref() == Some("date-time"))
        .map(|(id, _)| id.as_str())
        .collect();
    let named: BTreeSet<&str> = DATE_TIME_MEMBERS.iter().copied().collect();
    assert_eq!(
        named, declared_date_time,
        "case \"date-time members\": the service must name exactly the members the model \
         declares date-time on; it names {named:?} and the model declares \
         {declared_date_time:?}"
    );

    let other_form: BTreeSet<&str> = members
        .iter()
        .filter(|(_, format)| format.as_deref() != Some("date-time"))
        .map(|(id, _)| id.as_str())
        .collect();
    assert!(
        !other_form.is_empty(),
        "case \"other members\": this model declares format-less timestamp members too, so \
         the catalog must be selective"
    );
    let overlap: Vec<&&str> = other_form.intersection(&named).collect();
    assert!(
        overlap.is_empty(),
        "case \"other members\": a member the model does not declare date-time on must not \
         be named, got {overlap:?}"
    );
}

/// The instant `value` names, having first asserted it is on the wire in the RFC 3339
/// `date-time` form rather than as a JSON number.
fn date_time(case: &str, member: &str, value: &Value) -> DateTime {
    assert!(
        !value.is_number(),
        "case {case}: expected {member} as an RFC 3339 date-time string, got the JSON \
         number {value:?}"
    );
    let text = value
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: expected {member} as a JSON string, got {value:?}"));
    // The form restJson1 writes a `date-time` member in: a date, the `T` separator, a
    // time of day and the `Z` zone, with an optional fractional second.
    assert!(
        text.len() >= "1970-01-01T00:00:00Z".len()
            && text.as_bytes()[10] == b'T'
            && text.ends_with('Z'),
        "case {case}: expected {member} in the YYYY-MM-DDThh:mm:ss(.sss)Z form, got {text:?}"
    );
    DateTime::from_str(text, Format::DateTime).unwrap_or_else(|error| {
        panic!("case {case}: {member}={text:?} is not an RFC 3339 date-time: {error}")
    })
}

/// Assert each `member` of `object` is a `date-time` string, and hand back the rendering
/// of each so a later read can be compared against it.
fn date_time_members(case: &str, object: &Value, members: &[&str]) -> Vec<String> {
    members
        .iter()
        .map(|member| {
            date_time(case, member, &object[*member]);
            object[*member].as_str().unwrap_or_default().to_string()
        })
        .collect()
}

/// `CreateAgentSpace`, asserted to succeed, returning the response body.
async fn create_space(router: &MultiServiceRouter, case: &str, body: Value) -> Value {
    let (status, created) = call(router, "POST", "/v1/agentspaces", Some(body)).await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateAgentSpace, got {status}: {created}"
    );
    created
}

/// RULE applied to the AgentSpace: `CreateAgentSpace`, `GetAgentSpace`,
/// `UpdateAgentSpace` and each `ListAgentSpaces` entry report `createdAt`/`updatedAt` as
/// `date-time` strings, and a read renders the same instants the create answered.
///
/// Rows differ along which optional members the create names, since the rule is about
/// the timestamp members whatever else the space carries.
#[tokio::test]
async fn agent_space_instants_cross_the_wire_as_date_time_strings() {
    let router = new_router();
    let rows: Vec<(&str, Value)> = vec![
        ("name only", json!({"name": "instants-minimal"})),
        (
            "description and locale",
            json!({
                "name": "instants-described",
                "description": "a space with prose",
                "locale": "en-US",
            }),
        ),
        (
            "preferences and tags",
            json!({
                "name": "instants-preferences",
                "preferences": {"elevatedActionsEnabled": true},
                "tags": {"team": "ops"},
            }),
        ),
        (
            "an organization-scoped space",
            json!({"name": "instants-org", "awsSourceMode": "organization"}),
        ),
    ];

    for (case, body) in rows {
        let created = create_space(&router, case, body).await;
        let space = &created["agentSpace"];
        let rendered = date_time_members(case, space, &["createdAt", "updatedAt"]);
        let id = space["agentSpaceId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no agentSpaceId in {created}"));

        let (status, read) = call(&router, "GET", &format!("/v1/agentspaces/{id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAgentSpace, got {status}: {read}"
        );
        assert_eq!(
            date_time_members(case, &read["agentSpace"], &["createdAt", "updatedAt"]),
            rendered,
            "case {case:?}: the read renders the instants as {:?}, not as the create did \
             ({rendered:?})",
            read["agentSpace"]
        );

        let (status, listed) = call(&router, "POST", "/v1/agentspaces/list", None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListAgentSpaces, got {status}: {listed}"
        );
        let entry = listed["agentSpaces"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: no agentSpaces list in {listed}"))
            .iter()
            .find(|entry| entry["agentSpaceId"].as_str() == Some(id))
            .unwrap_or_else(|| panic!("case {case:?}: {id} is not listed in {listed}"));
        assert_eq!(
            date_time_members(case, entry, &["createdAt", "updatedAt"]),
            rendered,
            "case {case:?}: the listing renders the instants as {entry:?}, not as the \
             create did ({rendered:?})"
        );

        let (status, updated) = call(
            &router,
            "PATCH",
            &format!("/v1/agentspaces/{id}"),
            Some(json!({"description": "an updated description"})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from UpdateAgentSpace, got {status}: {updated}"
        );
        let after = date_time_members(case, &updated["agentSpace"], &["createdAt", "updatedAt"]);
        assert_eq!(
            after[0], rendered[0],
            "case {case:?}: the update moved createdAt to {:?} from {:?}",
            after[0], rendered[0]
        );
    }
}

/// RULE applied to the backlog plane: a task's `createdAt`/`updatedAt` target
/// `BackLogTimestamp`, which the model declares `@timestampFormat("date-time")`, so
/// `CreateBacklogTask` and `GetBacklogTask` report them as strings.
///
/// Rows differ along the task's type and priority and along whether it carries a
/// description, since the rule is about the instants whatever kind of task carries them.
#[tokio::test]
async fn backlog_task_instants_cross_the_wire_as_date_time_strings() {
    let router = new_router();
    let created_space = create_space(&router, "backlog", json!({"name": "instants-backlog"})).await;
    let space = created_space["agentSpace"]["agentSpaceId"]
        .as_str()
        .expect("the created space has an id")
        .to_string();

    // Rows: two `TaskType`s against two `Priority`s from the model's own value sets
    // (`smithy_query(query="shape", shape="TaskType,Priority")`), one of them described.
    let rows: Vec<(&str, Value)> = vec![
        (
            "investigation, critical",
            json!({"taskType": "INVESTIGATION", "title": "page", "priority": "CRITICAL"}),
        ),
        (
            "evaluation, low, described",
            json!({
                "taskType": "EVALUATION",
                "title": "review",
                "priority": "LOW",
                "description": "why this task exists",
            }),
        ),
    ];

    for (case, body) in rows {
        let (status, created) = call(
            &router,
            "POST",
            &format!("/backlog/agent-space/{space}/tasks"),
            Some(body),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateBacklogTask, got {status}: {created}"
        );
        let rendered = date_time_members(case, &created["task"], &["createdAt", "updatedAt"]);
        let task_id = created["task"]["taskId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no taskId in {created}"));

        let (status, read) = call(
            &router,
            "GET",
            &format!("/backlog/agent-space/{space}/tasks/{task_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetBacklogTask, got {status}: {read}"
        );
        assert_eq!(
            date_time_members(case, &read["task"], &["createdAt", "updatedAt"]),
            rendered,
            "case {case:?}: the read renders the instants as {:?}, not as the create did \
             ({rendered:?})",
            read["task"]
        );
    }
}

/// RULE applied to the Operator App: every authentication flow's `createdAt` carries
/// `@timestampFormat("date-time")`, so `EnableOperatorApp` and `GetOperatorApp` report it
/// as a string.
///
/// Rows differ along the authentication flow, each of which is its own modelled
/// configuration shape.
#[tokio::test]
async fn operator_app_instants_cross_the_wire_as_date_time_strings() {
    let router = new_router();
    let created_space = create_space(&router, "operator", json!({"name": "instants-operator"})).await;
    let space = created_space["agentSpace"]["agentSpaceId"]
        .as_str()
        .expect("the created space has an id")
        .to_string();

    // Rows: the `AuthFlow` values whose configuration this service reports an instant
    // for (`smithy_query(query="shape", shape="AuthFlow")`), each with the members its
    // own flow requires.
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "iam",
            "iam",
            json!({
                "authFlow": "iam",
                "operatorAppRoleArn": "arn:aws:iam::123456789012:role/operators",
            }),
        ),
        (
            "idc",
            "idc",
            json!({
                "authFlow": "idc",
                "operatorAppRoleArn": "arn:aws:iam::123456789012:role/operators",
                "idcInstanceArn": "arn:aws:sso:::instance/ssoins-1234567890abcdef",
            }),
        ),
        (
            "idp",
            "idp",
            json!({
                "authFlow": "idp",
                "operatorAppRoleArn": "arn:aws:iam::123456789012:role/operators",
                "issuerUrl": "https://idp.example.invalid/",
                "idpClientId": "client-id",
                "idpClientSecret": "client-secret",
                "provider": "Okta",
            }),
        ),
    ];

    for (case, member, body) in rows {
        let (status, enabled) = call(
            &router,
            "POST",
            &format!("/v1/agentspaces/{space}/operator"),
            Some(body),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from EnableOperatorApp, got {status}: {enabled}"
        );
        let rendered = date_time_members(case, &enabled[member], &["createdAt"]);

        let (status, read) = call(
            &router,
            "GET",
            &format!("/v2/agentspaces/{space}/operator"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetOperatorApp, got {status}: {read}"
        );
        assert_eq!(
            date_time_members(case, &read[member], &["createdAt"]),
            rendered,
            "case {case:?}: the read renders the instant as {:?}, not as the enablement \
             did ({rendered:?})",
            read[member]
        );
    }
}

