// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `ListTriggers`
//! (GET `/trigger/agent-space/{agentSpaceId}/triggers`).
//!
//! Every case drives the service through the same router the emulator serves, so the
//! routes, status codes, protocol envelope and state are all exercised.
//!
//! The rules under test:
//!
//! * The listing reports exactly the Triggers stored in the named agent space, each
//!   exactly as the resource's own read reports it, and reporting them changes nothing
//!   a later caller sees.
//! * A page is bounded by `maxResults` and resumed by an opaque `nextToken` that names
//!   the position the page stopped after, exclusively; the last page of a listing
//!   carries no token, and walking the pages yields the whole listing once.
//! * `status` narrows the listing to the Triggers whose stored status is that value.
//! * A `nextToken` this service did not issue names no position in the listing and is
//!   refused as invalid (400 `ValidationException`).
//! * A Trigger is reachable only through the agent space that owns it, so a listing
//!   addressed to a space the caller cannot reach fails closed (403).

use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::INVALID_PAGINATION_TOKEN_MESSAGE;

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which is
/// how the router resolves which service claims a request. Signature verification is
/// switched off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

/// The published bounds of `ListTriggersInput$maxResults` (`@range(min: 1, max: 100)`),
/// from `smithy_query(query="operation", operation="ListTriggers")`.
const MAX_RESULTS_MIN: i64 = 1;
const MAX_RESULTS_MAX: i64 = 100;

/// The published bounds of `ListTriggersInput$nextToken` (`NextToken`,
/// `@length(min: 1, max: 2048)`), from
/// `smithy_query(query="operation", operation="ListTriggers")`.
const NEXT_TOKEN_MAX_LEN: usize = 2048;

/// One emulator: a single shared engine behind the production router.
fn new_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_devopsagent_devopsagent::EmulatedService::new(engine),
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

/// The `message` of an error response.
fn error_message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// Create an agent space and return its id.
async fn create_space(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = call(router, "POST", "/v1/agentspaces", Some(json!({"name": name}))).await;
    assert_eq!(status, 201, "case {name:?}: expected 201, got {status}");
    body["agentSpace"]["agentSpaceId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no agentSpaceId in {body}"))
        .to_string()
}

/// Create one Trigger firing on `expression` with `status`, and return the `Trigger`
/// the create reports.
async fn create_trigger(
    router: &MultiServiceRouter,
    space: &str,
    expression: &str,
    status: Option<&str>,
) -> Value {
    let mut request = json!({
        "type": "SCHEDULE",
        "condition": {"schedule": {"expression": expression}},
        "action": {"agent": "custom", "prompt": "review the oncall backlog"},
    });
    if let Some(status) = status {
        request["status"] = json!(status);
    }
    let (code, body) = call(
        router,
        "POST",
        &format!("/trigger/agent-space/{space}/triggers"),
        Some(request),
    )
    .await;
    assert_eq!(
        code, 201,
        "case create {expression:?}/{status:?}: expected 201, got {code} with {body}"
    );
    body["trigger"].clone()
}

/// `GET .../triggers` in `space`, with the query `params` appended as given.
async fn list_triggers(
    router: &MultiServiceRouter,
    space: &str,
    params: &[(&str, String)],
) -> (u16, Value) {
    let mut uri = format!("/trigger/agent-space/{space}/triggers");
    for (index, (name, value)) in params.iter().enumerate() {
        let separator = if index == 0 { '?' } else { '&' };
        uri.push(separator);
        uri.push_str(name);
        uri.push('=');
        uri.push_str(value);
    }
    call(router, "GET", &uri, None).await
}

/// `GET .../triggers/{trigger_id}` in `space`.
async fn get_trigger(router: &MultiServiceRouter, space: &str, trigger_id: &str) -> (u16, Value) {
    call(
        router,
        "GET",
        &format!("/trigger/agent-space/{space}/triggers/{trigger_id}"),
        None,
    )
    .await
}

/// The `items` of a successful listing.
fn items(case: &str, body: &Value) -> Vec<Value> {
    body["items"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: items must be a list, got {body}"))
        .clone()
}

/// The `triggerId`s of a listing's items, in the order they were reported.
fn listed_ids(case: &str, body: &Value) -> Vec<String> {
    items(case, body)
        .iter()
        .map(|item| {
            item["triggerId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no triggerId in {item}"))
                .to_string()
        })
        .collect()
}

/// The fixture every listing case shares: one agent space holding Triggers that
/// differ in status, beside a second space whose Triggers must never be listed with
/// them.
///
/// The returned `Trigger` documents are what the creates reported, so a listing is
/// compared against the resource as the service itself renders it.
async fn fixture(router: &MultiServiceRouter, name: &str) -> (String, String, Vec<Value>) {
    let space = create_space(router, name).await;
    let other = create_space(router, &format!("{name}-other")).await;

    // The rows differ along the members a Trigger carries that a listing can select
    // on: the schedule it fires on and the status it is in — an omitted status (the
    // status a created Trigger starts in), an explicit one, and a status the model's
    // free-form `TriggerStatus` admits beyond those.
    let rows: &[(&str, Option<&str>)] = &[
        ("cron(0 9 * * ? *)", None),
        ("rate(1 day)", Some("DISABLED")),
        ("rate(12 hours)", Some("ENABLED")),
        ("cron(0 1 * * ? *)", Some("PAUSED")),
        ("rate(30 minutes)", Some("DISABLED")),
        ("cron(45 23 * * ? *)", None),
        ("rate(7 days)", Some("DISABLED")),
    ];
    let mut created = Vec::new();
    for (expression, status) in rows {
        created.push(create_trigger(router, &space, expression, *status).await);
    }
    // A Trigger of another space must never show up in this one's listing.
    create_trigger(router, &other, "rate(1 hour)", None).await;

    (space, other, created)
}

/// Every stored Trigger of the space, sorted the way the listing reports them, as a
/// `(triggerId, Trigger)` pair.
fn expected_order(created: &[Value]) -> Vec<(String, Value)> {
    let mut expected: Vec<(String, Value)> = created
        .iter()
        .map(|trigger| {
            (
                trigger["triggerId"]
                    .as_str()
                    .expect("created Trigger carries a triggerId")
                    .to_string(),
                trigger.clone(),
            )
        })
        .collect();
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    expected
}

/// A listing reports exactly the Triggers stored in the named space, each as the
/// resource's own read reports it, and reporting them changes nothing a later caller
/// sees.
#[tokio::test]
async fn list_triggers_reports_the_stored_triggers_of_one_space() {
    let router = new_router();
    let (space, other, created) = fixture(&router, "trigger-listing").await;
    let expected = expected_order(&created);

    let (status, first) = list_triggers(&router, &space, &[]).await;
    assert_eq!(
        status, 200,
        "case whole listing: expected 200, got {status} with {first}"
    );
    assert_eq!(
        listed_ids("whole listing", &first),
        expected.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(),
        "case whole listing: expected every stored Trigger in order, got {first}"
    );
    assert!(
        first.get("nextToken").is_none(),
        "case whole listing: a listing that fits one page carries no token, got {first}"
    );

    // Each listed item is the resource exactly as its own read renders it.
    for (id, trigger) in &expected {
        let listed = items("whole listing", &first)
            .into_iter()
            .find(|item| item["triggerId"].as_str() == Some(id.as_str()))
            .unwrap_or_else(|| panic!("case {id:?}: the listing must report this Trigger"));
        assert_eq!(
            listed, *trigger,
            "case {id:?}: the listing must report the created Trigger"
        );
        let (read_status, read) = get_trigger(&router, &space, id).await;
        assert_eq!(
            read_status, 200,
            "case {id:?}: expected 200, got {read_status} with {read}"
        );
        assert_eq!(
            read["trigger"], listed,
            "case {id:?}: the listing and the read must agree"
        );
    }

    // A report must not change what a later caller sees.
    let (_, second) = list_triggers(&router, &space, &[]).await;
    assert_eq!(
        second, first,
        "case repeated listing: two listings of one space must agree"
    );

    // The other space holds its own Trigger and only that one.
    let (status, listed_other) = list_triggers(&router, &other, &[]).await;
    assert_eq!(
        status, 200,
        "case other space: expected 200, got {status} with {listed_other}"
    );
    assert_eq!(
        items("other space", &listed_other).len(),
        1,
        "case other space: expected only its own Trigger, got {listed_other}"
    );
    for id in listed_ids("other space", &listed_other) {
        assert!(
            !expected.iter().any(|(stored, _)| *stored == id),
            "case other space: {id:?} belongs to the first space"
        );
    }

    // An agent space holding no Trigger is served an empty listing, not a refusal:
    // `items` is required, so it is present and empty.
    let empty_space = create_space(&router, "trigger-listing-empty").await;
    let (status, empty) = list_triggers(&router, &empty_space, &[]).await;
    assert_eq!(
        status, 200,
        "case empty space: expected 200, got {status} with {empty}"
    );
    assert_eq!(
        items("empty space", &empty),
        Vec::<Value>::new(),
        "case empty space: expected no items, got {empty}"
    );
    assert!(
        empty.get("nextToken").is_none(),
        "case empty space: an empty listing carries no token, got {empty}"
    );
}

/// `maxResults` bounds a page, the token resumes exclusively after it, and walking the
/// pages yields the whole listing once.
#[tokio::test]
async fn list_triggers_pages_the_listing_by_max_results() {
    let router = new_router();
    let (space, _, created) = fixture(&router, "trigger-listing-pages").await;
    let expected: Vec<String> = expected_order(&created)
        .into_iter()
        .map(|(id, _)| id)
        .collect();

    // The rows differ along the page size: the published minimum, sizes that divide
    // the listing and sizes that do not, exactly the stored count, one more than it,
    // and the published maximum.
    for page_size in [
        MAX_RESULTS_MIN,
        2,
        3,
        expected.len() as i64,
        expected.len() as i64 + 1,
        MAX_RESULTS_MAX,
    ] {
        let case = format!("maxResults={page_size}");
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        // Every page serves at least one Trigger, so the walk cannot run longer than
        // the listing itself; a page past that is the bug this bound catches.
        for page in 0..=expected.len() {
            let mut params = vec![("maxResults", page_size.to_string())];
            if let Some(token) = token.as_deref() {
                params.push(("nextToken", token.to_string()));
            }
            let (status, body) = list_triggers(&router, &space, &params).await;
            assert_eq!(
                status, 200,
                "case {case:?} page {page}: expected 200, got {status} with {body}"
            );
            let ids = listed_ids(&case, &body);
            assert!(
                ids.len() <= page_size as usize,
                "case {case:?} page {page}: expected at most {page_size} items, got {}",
                ids.len()
            );
            walked.extend(ids.iter().cloned());
            match body.get("nextToken").and_then(Value::as_str) {
                None => {
                    token = None;
                    break;
                }
                Some(next) => {
                    let last = ids
                        .last()
                        .unwrap_or_else(|| panic!("case {case:?} page {page}: a token with no item"));
                    assert_ne!(
                        next, last.as_str(),
                        "case {case:?} page {page}: the token must be opaque, not the identifier it stopped after"
                    );
                    token = Some(next.to_string());
                }
            }
        }
        assert!(
            token.is_none(),
            "case {case:?}: the walk must reach a page carrying no token, got {token:?}"
        );
        assert_eq!(
            walked, expected,
            "case {case:?}: the pages must yield the whole listing once, in order"
        );
        assert_eq!(
            walked.iter().collect::<BTreeSet<_>>().len(),
            walked.len(),
            "case {case:?}: no Trigger may be served twice"
        );
    }

    // One past either published bound of `maxResults` is outside the modelled range,
    // so the request is refused instead of served.
    for out_of_range in [MAX_RESULTS_MIN - 1, MAX_RESULTS_MAX + 1] {
        let case = format!("maxResults={out_of_range}");
        let (status, body) =
            list_triggers(&router, &space, &[("maxResults", out_of_range.to_string())]).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
    }
}

/// `status` narrows the listing to the Triggers whose stored status is that value, and
/// pages inside that narrowing.
#[tokio::test]
async fn list_triggers_filters_by_status() {
    let router = new_router();
    let (space, _, created) = fixture(&router, "trigger-listing-status").await;
    let expected = expected_order(&created);

    // Every status the fixture stores, plus statuses no stored Trigger is in: one the
    // fixture never used, and one that differs from a stored status only in case.
    let statuses: Vec<String> = {
        let mut stored: Vec<String> = expected
            .iter()
            .map(|(_, trigger)| trigger["status"].as_str().unwrap_or_default().to_string())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        stored.push("ARCHIVED".to_string());
        stored.push("enabled".to_string());
        stored
    };

    for status in statuses {
        let case = format!("status={status}");
        let want: Vec<String> = expected
            .iter()
            .filter(|(_, trigger)| trigger["status"].as_str() == Some(status.as_str()))
            .map(|(id, _)| id.clone())
            .collect();

        let (code, body) = list_triggers(&router, &space, &[("status", status.clone())]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected 200, got {code} with {body}"
        );
        assert_eq!(
            listed_ids(&case, &body),
            want,
            "case {case:?}: expected exactly the Triggers in that status, got {body}"
        );
        assert!(
            body.get("nextToken").is_none(),
            "case {case:?}: a filtered listing that fits one page carries no token, got {body}"
        );

        // The filter holds across pages too: one Trigger at a time still yields
        // exactly the Triggers in that status.
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        for page in 0..=expected.len() {
            let mut params = vec![
                ("status", status.clone()),
                ("maxResults", MAX_RESULTS_MIN.to_string()),
            ];
            if let Some(token) = token.as_deref() {
                params.push(("nextToken", token.to_string()));
            }
            let (code, body) = list_triggers(&router, &space, &params).await;
            assert_eq!(
                code, 200,
                "case {case:?} page {page}: expected 200, got {code} with {body}"
            );
            walked.extend(listed_ids(&case, &body));
            match body.get("nextToken").and_then(Value::as_str) {
                None => {
                    token = None;
                    break;
                }
                Some(next) => token = Some(next.to_string()),
            }
        }
        assert!(
            token.is_none(),
            "case {case:?}: the filtered walk must reach a page carrying no token"
        );
        assert_eq!(
            walked, want,
            "case {case:?}: the filtered pages must yield exactly the Triggers in that status"
        );
    }
}

/// A `nextToken` this service did not issue names no position in the listing, and a
/// listing addressed to an agent space the caller cannot reach fails closed.
#[tokio::test]
async fn list_triggers_refuses_a_token_it_did_not_issue() {
    let router = new_router();
    let (space, _, created) = fixture(&router, "trigger-listing-refusals").await;
    let expected = expected_order(&created);
    let stored_id = expected
        .first()
        .map(|(id, _)| id.clone())
        .expect("the fixture stores at least one Trigger");

    // A token this service DID issue over this listing resumes it, which is what the
    // malformed rows below are measured against.
    let (status, page) = list_triggers(&router, &space, &[("maxResults", "1".to_string())]).await;
    assert_eq!(
        status, 200,
        "case issued token: expected 200, got {status} with {page}"
    );
    let issued = page["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("case issued token: expected a token, got {page}"))
        .to_string();
    let (status, resumed) =
        list_triggers(&router, &space, &[("nextToken", issued.clone())]).await;
    assert_eq!(
        status, 200,
        "case issued token: expected 200, got {status} with {resumed}"
    );

    // Each row satisfies the modelled length of `nextToken`, so the boundary validator
    // passes it and the handler is what refuses it: a bare word, the cursor with no
    // version marker, the marker with nothing after it, a marker followed by
    // non-hexadecimal text, a token whose cursor is a stored identifier of ANOTHER
    // kind of resource (a token issued over the account's agent spaces), a cursor that
    // is not an identifier at all, and a token sitting exactly on the published
    // length bound.
    let space_token = {
        let (status, body) = call(
            &router,
            "POST",
            "/v1/agentspaces/list?maxResults=1",
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case agent-space token: expected 200, got {status} with {body}"
        );
        body["nextToken"]
            .as_str()
            .unwrap_or_else(|| panic!("case agent-space token: expected a token, got {body}"))
            .to_string()
    };
    let longest = format!("v1:{}", "a".repeat(NEXT_TOKEN_MAX_LEN - "v1:".len()));
    let malformed = [
        "not-a-token".to_string(),
        stored_id.clone(),
        hex::encode(stored_id.as_bytes()),
        "v1:".to_string(),
        "v1:zzzz".to_string(),
        format!("v2:{}", hex::encode(stored_id.as_bytes())),
        space_token,
        format!("v1:{}", hex::encode(b"goal-not-a-uuid")),
        format!("v1:{}", hex::encode(b"0")),
        longest,
    ];
    for case in malformed {
        let (status, body) = list_triggers(&router, &space, &[("nextToken", case.clone())]).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            INVALID_PAGINATION_TOKEN_MESSAGE,
            "case {case:?}: unexpected refusal message"
        );
        assert!(
            body.get("fieldList").is_none(),
            "case {case:?}: a token that violates no modelled constraint reports no fieldList, got {body}"
        );
    }

    // One character past the published length bound is outside the modelled
    // constraint, so the boundary validator refuses it before the handler sees it —
    // still a 400, by the modelled constraint rather than by the token's form.
    let too_long = "a".repeat(NEXT_TOKEN_MAX_LEN + 1);
    let (status, body) = list_triggers(&router, &space, &[("nextToken", too_long)]).await;
    assert_eq!(
        status, 400,
        "case token past its length bound: expected 400, got {status} with {body}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "case token past its length bound: expected ValidationException, got {body}"
    );

    // A Trigger lives inside the agent space that owns it, so a listing addressed to a
    // space the caller cannot reach fails closed and names no identifier at all.
    let (status, body) = list_triggers(&router, "as-ffffffffffffffff", &[]).await;
    assert_eq!(
        status, 403,
        "case absent space: expected 403, got {status} with {body}"
    );
    assert_eq!(
        error_code(&body),
        "AccessDeniedException",
        "case absent space: expected AccessDeniedException, got {body}"
    );
    assert_eq!(
        error_message(&body),
        "Access denied",
        "case absent space: unexpected refusal message"
    );

    // Refusing a listing stores nothing: the space still holds exactly its Triggers.
    let (status, after) = list_triggers(&router, &space, &[]).await;
    assert_eq!(
        status, 200,
        "case after refusals: expected 200, got {status} with {after}"
    );
    assert_eq!(
        listed_ids("after refusals", &after),
        expected.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(),
        "case after refusals: a refused listing must change nothing, got {after}"
    );
    assert_eq!(
        listed_ids("after refusals", &after).len(),
        created.len(),
        "case after refusals: expected the stored Triggers, got {after}"
    );
    // The resumed page from the issued token is still a page of this listing.
    assert!(
        listed_ids("issued token", &resumed)
            .iter()
            .all(|id| expected.iter().any(|(stored, _)| stored == id)),
        "case issued token: the resumed page must hold Triggers of this space"
    );
}
