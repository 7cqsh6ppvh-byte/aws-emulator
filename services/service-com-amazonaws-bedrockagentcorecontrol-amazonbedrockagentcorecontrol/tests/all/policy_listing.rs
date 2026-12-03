// SPDX-License-Identifier: CC0-1.0

//! `ListPolicies` — the enumeration of one policy engine's policies — end to end over HTTP.
//!
//! RULE under test: **a listing reports the policies stored in the policy engine its path
//! names, one entry per policy carrying exactly what the read of that policy reports, in a
//! deterministic order, a page at a time: `maxResults` entries (ten when the request names
//! none), with a `nextToken` only while entries are left, and the pages of a walk cover every
//! policy exactly once. An engine this account does not hold is the modelled 404 rather than
//! an empty page, a `nextToken` this service did not issue is the modelled 400, and
//! `targetResourceScope` narrows the listing to the policies whose own statement names that
//! resource.**
//!
//! Why it matters: a client enumerates a policy engine to discover what is in force —
//! verifying that a policy it created is there, or that one a rollback removed is gone — and
//! an enumeration that cannot be made, or that silently reports a page for an engine that
//! does not exist, leaves the client unable to tell "no policies" from "no engine".
//!
//! The rows differ along what the rule generalises over: how many policies the engine holds
//! against the page size asked for (fewer, exactly as many, more, and a page size of one),
//! whether `maxResults` is named at all, the member of the `definition` union each policy
//! carries, and the status a policy is in when the listing runs (the transient `CREATING`,
//! the settled `ACTIVE`, and one whose deletion has been accepted).

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The region the tests sign for.
const REGION: &str = "us-east-1";

/// The account every ARN this emulator mints carries.
const ACCOUNT: &str = "000000000000";

/// How long a clock-owed transition is waited for before the wait is a failure: generously
/// more than the span the policy plane owes, so a loaded host still reaches the condition.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How often a wait looks again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How many policies a page holds when the request names no `maxResults`: "If not specified,
/// the default is 10 policies per page, with a maximum of 100 per page"
/// (`smithy_query(query="operation", operation="ListPolicies")`).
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

/// A Cedar definition naming `action`, and — when `resource` is given — scoping the statement
/// to that resource ARN, which is where a policy states the resources it governs.
///
/// Every statement here CONSTRAINS its resource position: a policy of this plane has to name
/// a resource or restrict the position to a resource type, so a statement that named no
/// resource at all states the type instead — which still names no resource ARN, and so still
/// applies to no `targetResourceScope`.
fn cedar_definition(action: &str, resource: Option<&str>) -> Value {
    let statement = match resource {
        Some(resource) => format!(
            "permit(principal, action == Action::\"{action}\", resource == Resource::\"{resource}\");"
        ),
        None => format!(
            "permit(principal, action == Action::\"{action}\", resource is AgentCore::Gateway);"
        ),
    };
    json!({"cedar": {"statement": statement}})
}

/// A Dogwood definition, the other statement-carrying member of the union
/// (`smithy_query(query="shape", shape="PolicyDefinition")`).
fn dogwood_definition(tool: &str, resource: Option<&str>) -> Value {
    let statement = match resource {
        Some(resource) => format!(
            "forbid(principal, action, resource == Resource::\"{resource}\") when {{ tool == \
             \"{tool}\" }};"
        ),
        None => format!("forbid(principal, action, resource) when {{ tool == \"{tool}\" }};"),
    };
    json!({"policy": {"statement": statement}})
}

/// Create a policy engine and answer its `policyEngineId`.
async fn create_engine(router: &MultiServiceRouter, name: &str) -> String {
    let created = send(router, "POST", "/policy-engines", Some(&json!({"name": name}))).await;
    assert_eq!(
        created.status, 202,
        "setup: expected HTTP 202 from CreatePolicyEngine, got {} ({})",
        created.status, created.body
    );
    text(&created.body, "policyEngineId")
}

/// Create one policy in `engine_id` and answer its `policyId`.
async fn create_policy(
    router: &MultiServiceRouter,
    engine_id: &str,
    name: &str,
    definition: &Value,
) -> String {
    let created = send(
        router,
        "POST",
        &format!("/policy-engines/{engine_id}/policies"),
        Some(&json!({"name": name, "definition": definition})),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "setup: expected HTTP 202 from CreatePolicy, got {} ({})",
        created.status, created.body
    );
    text(&created.body, "policyId")
}

/// `ListPolicies`: `GET /policy-engines/{policyEngineId}/policies`, with `maxResults`,
/// `nextToken` and `targetResourceScope` as `@httpQuery` members.
async fn list_policies(
    router: &MultiServiceRouter,
    engine_id: &str,
    query: &[(&str, String)],
) -> Answer {
    let mut uri = format!("/policy-engines/{engine_id}/policies");
    for (index, (name, value)) in query.iter().enumerate() {
        uri.push(if index == 0 { '?' } else { '&' });
        uri.push_str(name);
        uri.push('=');
        uri.push_str(&value.replace(':', "%3A").replace('/', "%2F"));
    }
    send(router, "GET", &uri, None).await
}

/// The `policyId`s one listing page reports, in the order it reported them.
fn page_ids(page: &Value) -> Vec<String> {
    page["policies"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| text(entry, "policyId"))
                .collect()
        })
        .unwrap_or_default()
}

/// Walk every page of a listing with the page size `max_results` names, answering the ids in
/// the order they were reported and how many pages the walk took.
async fn walk(
    router: &MultiServiceRouter,
    case: &str,
    engine_id: &str,
    max_results: Option<usize>,
) -> (Vec<String>, usize) {
    let mut ids = Vec::new();
    let mut pages = 0;
    let mut next_token: Option<String> = None;
    loop {
        let mut query: Vec<(&str, String)> = Vec::new();
        if let Some(size) = max_results {
            query.push(("maxResults", size.to_string()));
        }
        if let Some(token) = &next_token {
            query.push(("nextToken", token.clone()));
        }
        let page = list_policies(router, engine_id, &query).await;
        assert_eq!(
            page.status, 200,
            "case {case:?}: expected HTTP 200 from ListPolicies, got {} ({})",
            page.status, page.body
        );
        pages += 1;
        ids.extend(page_ids(&page.body));
        match page.body.get("nextToken").and_then(Value::as_str) {
            Some(token) => next_token = Some(token.to_string()),
            None => return (ids, pages),
        }
        assert!(
            pages < 50,
            "case {case:?}: the walk did not end after {pages} pages, got {}",
            page.body
        );
    }
}

/// Look again until `condition` holds or [`SETTLE_DEADLINE`] passes: what a row waits for is
/// a CONDITION the clock makes true, never an elapsed time.
async fn poll_until<F, Fut>(case: &str, waiting_for: &str, mut look: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = (bool, String)>,
{
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (held, seen) = look().await;
        if held {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: timed out waiting for {waiting_for}; last saw {seen}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One row of the paging table: how many policies the engine holds and the page size the
/// walk asks for.
struct Row {
    case: &'static str,
    engine_name: &'static str,
    policies: usize,
    max_results: Option<usize>,
    expected_pages: usize,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an engine holding no policy at all",
            engine_name: "Empty_engine",
            policies: 0,
            max_results: None,
            expected_pages: 1,
        },
        Row {
            case: "fewer policies than the page size",
            engine_name: "Small_engine",
            policies: 3,
            max_results: Some(5),
            expected_pages: 1,
        },
        Row {
            case: "exactly as many policies as the page size",
            engine_name: "Exact_engine",
            policies: 4,
            max_results: Some(4),
            expected_pages: 1,
        },
        Row {
            case: "more policies than the page size",
            engine_name: "Paged_engine",
            policies: 7,
            max_results: Some(3),
            expected_pages: 3,
        },
        Row {
            case: "a page size of one, the smallest the model admits",
            engine_name: "Single_engine",
            policies: 4,
            max_results: Some(1),
            expected_pages: 4,
        },
        Row {
            case: "no page size named, so the documented default of ten holds",
            engine_name: "Default_engine",
            policies: 12,
            max_results: None,
            expected_pages: 2,
        },
    ]
}

/// RULE: a walk of the listing reports every policy of the engine exactly once, paged by the
/// size the request asked for.
#[tokio::test]
async fn a_listing_pages_over_every_policy_of_its_engine() {
    for row in rows() {
        let router = router();
        let case = row.case;
        let engine_id = create_engine(&router, row.engine_name).await;

        let mut created = Vec::new();
        for index in 0..row.policies {
            // Two definition unions across the rows, so a listing's entry is rendered from
            // whichever member the policy carries.
            let definition = if index % 2 == 0 {
                cedar_definition(&format!("invokeTool{index}"), None)
            } else {
                dogwood_definition(&format!("search{index}"), None)
            };
            created.push(
                create_policy(
                    &router,
                    &engine_id,
                    &format!("Policy_{index}"),
                    &definition,
                )
                .await,
            );
        }
        created.sort();

        let first = list_policies(
            &router,
            &engine_id,
            &row.max_results
                .map(|size| vec![("maxResults", size.to_string())])
                .unwrap_or_default(),
        )
        .await;
        assert_eq!(
            first.status, 200,
            "case {case:?}: expected HTTP 200 from ListPolicies, got {} ({})",
            first.status, first.body
        );
        let page_size = row.max_results.unwrap_or(DEFAULT_PAGE_SIZE);
        assert_eq!(
            page_ids(&first.body).len(),
            row.policies.min(page_size),
            "case {case:?}: expected a first page of {} entries, got {}",
            row.policies.min(page_size),
            first.body
        );
        assert_eq!(
            first.body.get("nextToken").is_some(),
            row.policies > page_size,
            "case {case:?}: a nextToken is reported only while entries are left, got {}",
            first.body
        );

        let (walked, pages) = walk(&router, case, &engine_id, row.max_results).await;
        assert_eq!(
            pages, row.expected_pages,
            "case {case:?}: expected the walk to take {} pages, got {pages}",
            row.expected_pages
        );
        assert_eq!(
            walked, created,
            "case {case:?}: expected the walk to report every policy exactly once, in id order, \
             got {walked:?}"
        );
    }
}

/// RULE: every entry of a listing carries exactly what the read of that policy reports —
/// whatever status the policy is in when the listing runs.
#[tokio::test]
async fn each_entry_is_what_the_read_of_that_policy_reports() {
    let router = router();
    let case = "one engine, policies in three statuses";
    let engine_id = create_engine(&router, "Mixed_engine").await;

    let transient = create_policy(
        &router,
        &engine_id,
        "StillCreating",
        &cedar_definition("invokeTool", None),
    )
    .await;
    let settled = create_policy(
        &router,
        &engine_id,
        "Settled",
        &dogwood_definition("search", None),
    )
    .await;
    let deleting = create_policy(
        &router,
        &engine_id,
        "OnItsWayOut",
        &cedar_definition("readMemory", None),
    )
    .await;

    // The create is asynchronous, so a policy reports `CREATING` until the clock owes it
    // `ACTIVE`: the listing reports whichever status the policy is in, which is what the
    // read of the same policy reports at that instant.
    let listed = list_policies(&router, &engine_id, &[]).await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: expected HTTP 200 from ListPolicies, got {} ({})",
        listed.status, listed.body
    );
    assert_eq!(
        page_ids(&listed.body).len(),
        3,
        "case {case:?}: expected the three policies of the engine, got {}",
        listed.body
    );

    // Wait for the two that are left alone to settle, then accept one deletion, and compare
    // every entry against the read of its own policy.
    for policy_id in [&transient, &settled] {
        poll_until(case, "the policy to settle into ACTIVE", || async {
            let read = send(
                &router,
                "GET",
                &format!("/policy-engines/{engine_id}/policies/{policy_id}"),
                None,
            )
            .await;
            let status = text(&read.body, "status");
            (status == "ACTIVE", format!("{} ({})", read.status, read.body))
        })
        .await;
    }
    let accepted = send(
        &router,
        "DELETE",
        &format!("/policy-engines/{engine_id}/policies/{deleting}"),
        None,
    )
    .await;
    assert_eq!(
        accepted.status, 202,
        "case {case:?}: expected HTTP 202 from DeletePolicy, got {} ({})",
        accepted.status, accepted.body
    );

    let listed = list_policies(&router, &engine_id, &[]).await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: expected HTTP 200 from ListPolicies, got {} ({})",
        listed.status, listed.body
    );
    let entries = listed.body["policies"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for entry in &entries {
        let policy_id = text(entry, "policyId");
        let read = send(
            &router,
            "GET",
            &format!("/policy-engines/{engine_id}/policies/{policy_id}"),
            None,
        )
        .await;
        assert_eq!(
            read.status, 200,
            "case {case:?} ({policy_id}): the listed policy resolves through GetPolicy, got {} \
             ({})",
            read.status, read.body
        );
        for member in [
            "policyId",
            "name",
            "policyEngineId",
            "policyArn",
            "enforcementMode",
            "definition",
            "statusReasons",
        ] {
            assert_eq!(
                entry.get(member),
                read.body.get(member),
                "case {case:?} ({policy_id}): expected the listing's {member} to be what the \
                 read reports, got {:?} against {:?}",
                entry.get(member),
                read.body.get(member)
            );
        }
        assert_eq!(
            entry["policyArn"].as_str(),
            Some(
                format!(
                    "arn:aws:bedrock-agentcore:{REGION}:{ACCOUNT}:policy-engine/{engine_id}/policy/{policy_id}"
                )
                .as_str()
            ),
            "case {case:?} ({policy_id}): expected the modelled PolicyArn, got {entry}"
        );
    }
    assert!(
        entries
            .iter()
            .any(|entry| text(entry, "policyId") == deleting
                && text(entry, "status") == "DELETING"),
        "case {case:?}: a policy whose deletion was accepted is still listed, in DELETING, got \
         {entries:?}"
    );
}

/// RULE: `targetResourceScope` narrows the listing to the policies whose own statement names
/// that resource.
///
/// The rows differ along the scope asked for: the resource one policy names, the resource
/// another names, a resource no policy of the engine names, and no scope at all.
#[tokio::test]
async fn a_scope_narrows_the_listing_to_the_policies_that_name_it() {
    let router = router();
    let engine_id = create_engine(&router, "Scoped_engine").await;

    let gateway = format!("arn:aws:bedrock-agentcore:{REGION}:{ACCOUNT}:gateway/scoped-0123456789");
    let runtime = format!("arn:aws:bedrock-agentcore:{REGION}:{ACCOUNT}:runtime/scoped_rt-0123456789");
    let unnamed = format!("arn:aws:bedrock-agentcore:{REGION}:{ACCOUNT}:memory/other-0123456789");

    let on_the_gateway = create_policy(
        &router,
        &engine_id,
        "OnTheGateway",
        &cedar_definition("invokeTool", Some(&gateway)),
    )
    .await;
    let on_the_runtime = create_policy(
        &router,
        &engine_id,
        "OnTheRuntime",
        &dogwood_definition("search", Some(&runtime)),
    )
    .await;
    let unscoped = create_policy(
        &router,
        &engine_id,
        "Unscoped",
        &cedar_definition("readMemory", None),
    )
    .await;

    // (case, the scope asked for, the policies the listing must report)
    let rows: Vec<(&str, Option<&str>, Vec<&String>)> = vec![
        (
            "no scope at all, so every policy of the engine",
            None,
            vec![&on_the_gateway, &on_the_runtime, &unscoped],
        ),
        (
            "the gateway one policy's statement names",
            Some(&gateway),
            vec![&on_the_gateway],
        ),
        (
            "the runtime the other policy's statement names",
            Some(&runtime),
            vec![&on_the_runtime],
        ),
        (
            "a resource no policy of the engine names",
            Some(&unnamed),
            Vec::new(),
        ),
        (
            "the gateway ARN with its resource part extended, which no statement names",
            Some("arn:aws:bedrock-agentcore:us-east-1:000000000000:gateway/scoped-0123456789x"),
            Vec::new(),
        ),
    ];

    for (case, scope, expected) in rows {
        let query = scope
            .map(|scope| vec![("targetResourceScope", scope.to_string())])
            .unwrap_or_default();
        let listed = list_policies(&router, &engine_id, &query).await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: expected HTTP 200 from ListPolicies, got {} ({})",
            listed.status, listed.body
        );
        let mut reported = page_ids(&listed.body);
        reported.sort();
        let mut wanted: Vec<String> = expected.into_iter().cloned().collect();
        wanted.sort();
        assert_eq!(
            reported, wanted,
            "case {case:?}: expected the listing to report {wanted:?}, got {reported:?}"
        );
    }
}

/// RULE: a listing answers only for an engine this account HOLDS, and only for a `nextToken`
/// this service issued.
#[tokio::test]
async fn a_listing_refuses_an_engine_it_does_not_hold_and_a_token_it_did_not_issue() {
    let router = router();
    let engine_id = create_engine(&router, "Refusing_engine").await;
    create_policy(
        &router,
        &engine_id,
        "Listed",
        &cedar_definition("invokeTool", None),
    )
    .await;

    // `ResourceId` is 12..59 characters matching `^[A-Za-z][A-Za-z0-9_]*-[a-z0-9_]{10}$`, so
    // every id below is inside the modelled constraints and the refusal is the handler's.
    for (case, absent) in [
        ("an id no policy engine of this account holds", "absent-0123456789"),
        ("another well-formed id", "Engine_none-0123456789"),
    ] {
        let refused = list_policies(&router, absent, &[]).await;
        assert_eq!(
            (
                refused.status,
                error_code(&refused.body).as_str(),
                text(&refused.body, "message")
            ),
            (
                404,
                "ResourceNotFoundException",
                format!("Policy engine with ID {absent} not found")
            ),
            "case {case:?}: expected the modelled 404 naming the engine, got {} ({})",
            refused.status,
            refused.body
        );
    }

    for (case, token) in [
        ("a token this service never issued", "not-a-token"),
        ("a token that is not even hex", "zzzz"),
    ] {
        let refused = list_policies(
            &router,
            &engine_id,
            &[("nextToken", token.to_string())],
        )
        .await;
        assert_eq!(
            (refused.status, error_code(&refused.body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected the modelled 400 for a foreign token, got {} ({})",
            refused.status,
            refused.body
        );
    }
}
