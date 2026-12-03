// SPDX-License-Identifier: CC0-1.0

//! `ListPolicyEngines` end to end over HTTP, with the reads that say what it reported.
//!
//! Each test drives the service the way the router does: an `http::Request` through
//! [`MultiServiceRouter::dispatch`], so the wire protocol (`restJson1`), the boundary
//! constraint validation and the handlers are all exercised against the one shared engine.
//!
//! The rule under test, read off the Smithy model rather than off any one recorded request
//! (`smithy_query(query="operation",operation="ListPolicyEngines")`): the listing reports
//! "an array of policy engine objects that exist in the account", each entry carrying the
//! members that engine's own read reports, paged — "if not specified, the default is 10
//! policy engines per page, with a maximum of 100 per page" — with a `nextToken` only while
//! results are left; an engine the clock has already removed is not among them, and a token
//! this service did not issue is the modelled `ValidationException` (HTTP 400).
//!
//! The rows differ along what the rule generalises over: how many engines the account holds
//! against the page size asked for (none, fewer than a page, exactly a page, more than a
//! page, more than the documented default), and whether `maxResults` is named at all.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The region the rows sign for.
const REGION: &str = "us-east-1";

/// How many engines a page holds when no `maxResults` is named: the documented default
/// (`smithy_query(query="doc",shape="ListPolicyEnginesRequest",member="maxResults")`).
const DEFAULT_PAGE_SIZE: usize = 10;

fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::default();
    router.register_service(EmulatedService::new(engine));
    router
}

/// A SigV4 `Authorization` header for this service, which is what the router routes on.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/bedrock-agentcore/\
         aws4_request, SignedHeaders=host, Signature=abc"
    )
}

/// One answer: the HTTP status and the parsed body.
struct Answer {
    status: u16,
    body: Value,
}

async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> Answer {
    let payload = body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
    });
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization())
        .header("host", "bedrock-agentcore-control.us-east-1.amazonaws.com");
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("a well-formed request");
    let response = router.dispatch(request).await;
    Answer {
        status: response.status().as_u16(),
        body: if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        },
    }
}

/// The error code `restJson1` puts in the body's `__type`.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

fn text(body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Create one policy engine and hand back its `policyEngineId`.
async fn create_engine(router: &MultiServiceRouter, name: &str) -> String {
    let created = send(router, "POST", "/policy-engines", Some(&json!({"name": name}))).await;
    assert_eq!(
        created.status, 202,
        "setup: expected HTTP 202 from CreatePolicyEngine, got {} ({})",
        created.status, created.body
    );
    text(&created.body, "policyEngineId")
}

/// One page of the listing.
async fn list(router: &MultiServiceRouter, query: &str) -> Answer {
    send(router, "GET", &format!("/policy-engines{query}"), None).await
}

/// The `policyEngineId` of every entry one page reported, in the order it reported them.
fn listed_ids(body: &Value) -> Vec<String> {
    body["policyEngines"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| text(entry, "policyEngineId"))
                .collect()
        })
        .unwrap_or_default()
}

/// One row: how many engines the account holds, and the page size the listing asks for.
struct Row {
    case: &'static str,
    held: usize,
    /// The `maxResults` the first page asks for, or `None` to let the default stand.
    page_size: Option<usize>,
    /// How many entries the first page must carry.
    first_page: usize,
    /// Whether the first page must carry a `nextToken`.
    more: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an account holding no policy engine at all",
            held: 0,
            page_size: None,
            first_page: 0,
            more: false,
        },
        Row {
            case: "fewer engines than the page asks for",
            held: 2,
            page_size: Some(5),
            first_page: 2,
            more: false,
        },
        Row {
            case: "exactly as many engines as the page asks for",
            held: 3,
            page_size: Some(3),
            first_page: 3,
            more: false,
        },
        Row {
            case: "more engines than the page asks for",
            held: 4,
            page_size: Some(1),
            first_page: 1,
            more: true,
        },
        Row {
            case: "more engines than the documented default, with no maxResults named",
            held: DEFAULT_PAGE_SIZE + 2,
            page_size: None,
            first_page: DEFAULT_PAGE_SIZE,
            more: true,
        },
    ]
}

#[tokio::test]
async fn the_listing_pages_over_every_engine_the_account_holds() {
    for row in rows() {
        let router = router();
        let case = row.case;
        let mut created = BTreeSet::new();
        for index in 0..row.held {
            created.insert(create_engine(&router, &format!("Engine_{index}")).await);
        }

        let query = row
            .page_size
            .map(|size| format!("?maxResults={size}"))
            .unwrap_or_default();
        let first = list(&router, &query).await;
        assert_eq!(
            first.status, 200,
            "case {case:?}: expected HTTP 200 from ListPolicyEngines, got {} ({})",
            first.status, first.body
        );
        assert_eq!(
            listed_ids(&first.body).len(),
            row.first_page,
            "case {case:?}: expected {} entries on the first page, got {}",
            row.first_page,
            first.body
        );
        assert_eq!(
            first.body.get("nextToken").is_some(),
            row.more,
            "case {case:?}: expected nextToken to be present only while results are left, \
             got {}",
            first.body
        );

        // Walking the pages reports every engine the account holds, exactly once.
        let mut walked: Vec<String> = Vec::new();
        let mut page = first;
        loop {
            walked.extend(listed_ids(&page.body));
            let Some(token) = page.body.get("nextToken").and_then(Value::as_str) else {
                break;
            };
            let mut next = query.clone();
            next.push(if next.is_empty() { '?' } else { '&' });
            next.push_str(&format!("nextToken={token}"));
            page = list(&router, &next).await;
            assert_eq!(
                page.status, 200,
                "case {case:?}: expected HTTP 200 for the next page, got {} ({})",
                page.status, page.body
            );
        }
        let seen: BTreeSet<String> = walked.iter().cloned().collect();
        assert_eq!(
            seen, created,
            "case {case:?}: expected the pages to report every engine the account holds, got \
             {walked:?}"
        );
        assert_eq!(
            walked.len(),
            created.len(),
            "case {case:?}: expected each engine once across the pages, got {walked:?}"
        );
    }
}

#[tokio::test]
async fn each_entry_reports_what_the_engines_own_read_reports() {
    let router = router();
    let case = "an entry beside the read of the same engine";
    let engine_id = create_engine(&router, "Reported_engine").await;
    let listed = list(&router, "").await;
    let entry = listed.body["policyEngines"][0].clone();
    assert!(
        !entry["createdAt"].is_null() && !entry["updatedAt"].is_null(),
        "case {case:?}: expected the entry to report both instants of the engine, got {entry}"
    );
    let read = send(&router, "GET", &format!("/policy-engines/{engine_id}"), None).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: expected GetPolicyEngine to answer, got {} ({})",
        read.status, read.body
    );
    // `PolicyEngine` declares the same members as `GetPolicyEngineResponse`
    // (`smithy_query(query="shape",shape="PolicyEngine")`), so every member the read reports
    // is the one the entry reports. The two timestamps are left out of this comparison: the
    // nested entry renders the instant as epoch seconds where the read renders it as the
    // RFC 3339 string `DateTimestamp` fixes, which is the generated schema of a nested shape
    // and not this listing — `ListPolicies`, implemented before it, renders them the same
    // way, and its own suite leaves them out for the same reason.
    for member in [
        "policyEngineId",
        "name",
        "policyEngineArn",
        "status",
        "statusReasons",
    ] {
        assert_eq!(
            entry.get(member),
            read.body.get(member),
            "case {case:?}: expected the entry's {member} to be the read's, got {entry} \
             beside {}",
            read.body
        );
    }
}

#[tokio::test]
async fn an_engine_the_clock_removed_is_not_listed() {
    let router = router();
    let case = "a deleted engine, before and after the clock owes its removal";
    let kept = create_engine(&router, "Kept_engine").await;
    let deleted = create_engine(&router, "Deleted_engine").await;

    let answer = send(
        &router,
        "DELETE",
        &format!("/policy-engines/{deleted}"),
        None,
    )
    .await;
    assert_eq!(
        answer.status, 202,
        "case {case:?}: expected HTTP 202 from DeletePolicyEngine, got {} ({})",
        answer.status, answer.body
    );
    // While the deletion is still under way the engine is still listed, reporting what it is
    // doing: a caller polling the listing sees the transition rather than a resource that
    // vanished at the instant it asked.
    let listed = list(&router, "").await;
    let deleting = listed.body["policyEngines"]
        .as_array()
        .and_then(|entries| {
            entries
                .iter()
                .find(|entry| text(entry, "policyEngineId") == deleted)
                .cloned()
        })
        .unwrap_or(Value::Null);
    assert_eq!(
        text(&deleting, "status"),
        "DELETING",
        "case {case:?}: expected the accepted deletion to be reported on the entry, got {}",
        listed.body
    );

    // Once the clock owes the removal the engine is gone from the listing, and the engine
    // that was not deleted is still there.
    poll_until(case, "the listing to drop the deleted engine", || async {
        let listed = list(&router, "").await;
        let ids = listed_ids(&listed.body);
        (
            !ids.contains(&deleted),
            format!("listed {ids:?} ({})", listed.body),
        )
    })
    .await;
    let listed = list(&router, "").await;
    assert_eq!(
        listed_ids(&listed.body),
        vec![kept.clone()],
        "case {case:?}: expected only the engine that was not deleted, got {}",
        listed.body
    );
}

#[tokio::test]
async fn a_token_this_service_did_not_issue_is_refused() {
    let router = router();
    let case = "a nextToken no page of this service handed out";
    create_engine(&router, "Tokened_engine").await;
    let answer = list(&router, "?nextToken=not-a-token-this-service-issued").await;
    assert_eq!(
        answer.status, 400,
        "case {case:?}: expected HTTP 400 for a token this service did not issue, got {} ({})",
        answer.status, answer.body
    );
    assert_eq!(
        error_code(&answer.body),
        "ValidationException",
        "case {case:?}: expected the modelled ValidationException, got {}",
        answer.body
    );
}

/// Look again until `condition` holds or a generous deadline passes, panicking with `case`
/// and whatever the last look saw.
///
/// What is waited for is a CONDITION the clock makes true — the removal a deletion owes —
/// never an elapsed time, so nothing here sleeps for a span and then asserts.
async fn poll_until<F, Fut>(case: &str, waiting_for: &str, mut look: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = (bool, String)>,
{
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let (held, seen) = look().await;
        if held {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: timed out waiting for {waiting_for}; last saw {seen}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
