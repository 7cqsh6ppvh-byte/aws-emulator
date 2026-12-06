// SPDX-License-Identifier: CC0-1.0

//! `ListEvaluators` end to end over HTTP, beside the reads that say what it reported.
//!
//! Each test drives the service the way the router does: an `http::Request` through
//! [`MultiServiceRouter::dispatch`], so the wire protocol (`restJson1`), the boundary
//! constraint validation and the handlers are all exercised against the one shared engine.
//!
//! The rule under test, read off the Smithy model rather than off any one recorded request
//! (`smithy_query(query="operation",operation="ListEvaluators")` and
//! `smithy_query(query="shape",shape="EvaluatorSummary")`): the listing reports the
//! evaluators the account holds, each entry carrying every member `EvaluatorSummary`
//! declares off the same record that evaluator's own read answers from, paged by
//! `maxResults` (modelled range 1..100) with a `nextToken` only while results are left; an
//! evaluator the clock has already removed is not among them, and a token this service did
//! not issue is the modelled `ValidationException` (HTTP 400).
//!
//! The rows differ along what the rule generalises over: how many evaluators the account
//! holds against the page size asked for (none, fewer than a page, exactly a page, more than
//! a page, more than the modelled maximum with no page size named), which `EvaluatorConfig`
//! member each evaluator was configured with (so each `EvaluatorType` a create can mint is
//! reported), and whether an online evaluation configuration holds the evaluator locked.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The region the rows sign for, which the ARNs they assert carry.
const REGION: &str = "us-east-1";

/// The account id every emulated ARN carries.
const ACCOUNT: &str = "000000000000";

/// `maxResults`'s modelled ceiling (range 1..100), which is also how many entries a page
/// holds when the caller names no page size.
const MAX_PAGE_SIZE: usize = 100;

/// A customer managed key inside `KmsKeyArn`'s pattern
/// `^arn:aws(|-cn|-us-gov):kms:[a-zA-Z0-9-]*:[0-9]{12}:key/[a-zA-Z0-9-]{36}$`.
const KMS_KEY: &str = "arn:aws:kms:us-east-1:000000000000:key/12345678-1234-1234-1234-123456789012";

/// A Lambda function inside `LambdaArn`'s pattern, for the code-based configuration.
const LAMBDA: &str = "arn:aws:lambda:us-east-1:000000000000:function:evaluatorJudge";

/// An IAM role ARN inside `RoleArn`'s pattern
/// `^arn:aws(-[^:]+)?:iam::([0-9]{12})?:role/.+$`, for the online evaluation configuration
/// the lock test creates.
const EXECUTION_ROLE: &str = "arn:aws:iam::000000000000:role/AgentCoreEvaluation";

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

/// An LLM-as-a-Judge configuration, the `EvaluatorConfig` member that carries instructions
/// and a rating scale. The instructions reference a placeholder the SESSION level allows.
fn llm_as_a_judge() -> Value {
    json!({"llmAsAJudge": {
        "instructions": "Rate the agent's answer given {{context}}.",
        "ratingScale": {"numerical": [
            {"definition": "the answer is wrong", "value": 1.0, "label": "poor"},
            {"definition": "the answer is right", "value": 5.0, "label": "good"}
        ]},
        "modelConfig": {"bedrockEvaluatorModelConfig": {
            "modelId": "anthropic.claude-3-sonnet",
            "inferenceConfig": {"maxTokens": 512, "temperature": 0.5, "topP": 0.25}
        }}
    }})
}

/// A code-based configuration: a customer-managed Lambda function.
fn code_based() -> Value {
    json!({"codeBased": {"lambdaConfig": {
        "lambdaArn": LAMBDA,
        "lambdaTimeoutInSeconds": 30
    }}})
}

/// A derived configuration: a base evaluator the service provides, run on the caller's own
/// model. `Builtin.Correctness` is one of the `Builtin.…` forms `EvaluatorId` admits.
fn derived() -> Value {
    json!({"derived": {
        "baseEvaluatorId": "Builtin.Correctness",
        "modelConfig": {"responsesEvaluatorModelConfig": {
            "modelId": "openai.gpt-4",
            "maxOutputTokens": 256,
            "temperature": 0.5,
            "topP": 0.75,
            "reasoning": {"effort": "low"}
        }}
    }})
}

/// Create one evaluator from `body` and hand back its `evaluatorId`.
async fn create_evaluator(router: &MultiServiceRouter, body: &Value) -> String {
    let created = send(router, "POST", "/evaluators/create", Some(body)).await;
    assert_eq!(
        created.status, 202,
        "setup: expected HTTP 202 from CreateEvaluator, got {} ({})",
        created.status, created.body
    );
    text(&created.body, "evaluatorId")
}

/// Create one LLM-as-a-Judge evaluator named `name`, the shape of evaluator the paging rows
/// fill the account with.
async fn create_named(router: &MultiServiceRouter, name: &str) -> String {
    create_evaluator(
        router,
        &json!({
            "evaluatorName": name,
            "evaluatorConfig": llm_as_a_judge(),
            "level": "SESSION"
        }),
    )
    .await
}

/// One page of the listing. `ListEvaluators` is `POST /evaluators`, with `maxResults` and
/// `nextToken` carried as query parameters.
async fn list(router: &MultiServiceRouter, query: &str) -> Answer {
    send(router, "POST", &format!("/evaluators{query}"), None).await
}

/// The `evaluatorId` of every entry one page reported, in the order it reported them.
fn listed_ids(body: &Value) -> Vec<String> {
    body["evaluators"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| text(entry, "evaluatorId"))
                .collect()
        })
        .unwrap_or_default()
}

/// The entry one page reported for `evaluator_id`, or `Value::Null` when it reported none.
fn listed_entry(body: &Value, evaluator_id: &str) -> Value {
    body["evaluators"]
        .as_array()
        .and_then(|entries| {
            entries
                .iter()
                .find(|entry| text(entry, "evaluatorId") == evaluator_id)
                .cloned()
        })
        .unwrap_or(Value::Null)
}

/// One row: how many evaluators the account holds, and the page size the listing asks for.
struct Row {
    case: &'static str,
    held: usize,
    /// The `maxResults` each page asks for, or `None` to let the service's own page hold.
    page_size: Option<usize>,
    /// How many entries the first page must carry.
    first_page: usize,
    /// Whether the first page must carry a `nextToken`.
    more: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an account holding no evaluator at all",
            held: 0,
            page_size: None,
            first_page: 0,
            more: false,
        },
        Row {
            case: "fewer evaluators than the page asks for",
            held: 2,
            page_size: Some(5),
            first_page: 2,
            more: false,
        },
        Row {
            case: "exactly as many evaluators as the page asks for",
            held: 3,
            page_size: Some(3),
            first_page: 3,
            more: false,
        },
        Row {
            case: "more evaluators than the page asks for",
            held: 4,
            page_size: Some(1),
            first_page: 1,
            more: true,
        },
        Row {
            case: "a page asking for the modelled maximum, with more evaluators held",
            held: MAX_PAGE_SIZE + 1,
            page_size: Some(MAX_PAGE_SIZE),
            first_page: MAX_PAGE_SIZE,
            more: true,
        },
        Row {
            case: "more evaluators than one page holds, with no maxResults named",
            held: MAX_PAGE_SIZE + 1,
            page_size: None,
            first_page: MAX_PAGE_SIZE,
            more: true,
        },
    ]
}

#[tokio::test]
async fn the_listing_pages_over_every_evaluator_the_account_holds() {
    for row in rows() {
        let router = router();
        let case = row.case;
        let mut created = BTreeSet::new();
        for index in 0..row.held {
            // `CustomEvaluatorName` is `^[a-zA-Z][a-zA-Z0-9_]{0,47}$`.
            created.insert(create_named(&router, &format!("Evaluator_{index}")).await);
        }

        let query = row
            .page_size
            .map(|size| format!("?maxResults={size}"))
            .unwrap_or_default();
        let first = list(&router, &query).await;
        assert_eq!(
            first.status, 200,
            "case {case:?}: expected HTTP 200 from ListEvaluators, got {} ({})",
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
            "case {case:?}: expected nextToken to be present only while results are left, got {}",
            first.body
        );

        // Walking the pages reports every evaluator the account holds, exactly once.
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
            "case {case:?}: expected the pages to report every evaluator the account holds, got \
             {walked:?}"
        );
        assert_eq!(
            walked.len(),
            created.len(),
            "case {case:?}: expected each evaluator once across the pages, got {walked:?}"
        );
    }
}

#[tokio::test]
async fn each_entry_reports_what_the_evaluators_own_read_reports() {
    let router = router();
    // One create per `EvaluatorConfig` member, so every `EvaluatorType` a create of this
    // account can mint is reported by the listing.
    let creates = [
        (
            "an LLM-as-a-Judge evaluator with every optional member",
            json!({
                "evaluatorName": "judgeListed",
                "description": "the evaluator the listing reports",
                "evaluatorConfig": llm_as_a_judge(),
                "level": "SESSION",
                "kmsKeyArn": KMS_KEY,
                "tags": {"owner": "agentcore"}
            }),
            "Custom",
        ),
        (
            "a code-based evaluator with the required members alone",
            json!({
                "evaluatorName": "codeListed",
                "evaluatorConfig": code_based(),
                "level": "TOOL_CALL"
            }),
            "CustomCode",
        ),
        (
            "a derived evaluator at trace level",
            json!({
                "evaluatorName": "derivedListed",
                "evaluatorConfig": derived(),
                "level": "TRACE"
            }),
            "CustomDerived",
        ),
    ];

    let mut expected = Vec::new();
    for (case, body, evaluator_type) in &creates {
        expected.push((
            *case,
            create_evaluator(&router, body).await,
            body.clone(),
            *evaluator_type,
        ));
    }

    let listed = list(&router, "").await;
    assert_eq!(
        listed.status, 200,
        "expected HTTP 200 from ListEvaluators, got {} ({})",
        listed.status, listed.body
    );

    for (case, id, body, evaluator_type) in &expected {
        let entry = listed_entry(&listed.body, id);
        let name = text(body, "evaluatorName");
        let expected_arn = format!("arn:aws:bedrock-agentcore:{REGION}:{ACCOUNT}:evaluator/{id}");
        assert_eq!(
            (
                text(&entry, "evaluatorId"),
                text(&entry, "evaluatorArn"),
                text(&entry, "evaluatorName"),
                text(&entry, "evaluatorType"),
                text(&entry, "provider"),
                text(&entry, "level"),
                text(&entry, "status")
            ),
            (
                id.clone(),
                expected_arn,
                name,
                (*evaluator_type).to_string(),
                "Custom".to_string(),
                text(body, "level"),
                "ACTIVE".to_string()
            ),
            "case {case:?}: expected the entry to report the evaluator the create minted, got \
             {entry}"
        );
        for member in ["description", "kmsKeyArn"] {
            assert_eq!(
                entry.get(member),
                body.get(member),
                "case {case:?}: expected the entry's {member} to be the one the create \
                 persisted, got {entry}"
            );
        }
        assert!(
            !entry["createdAt"].is_null() && !entry["updatedAt"].is_null(),
            "case {case:?}: expected the entry to report both instants of the evaluator, got \
             {entry}"
        );
        // `EvaluatorSummary` declares no configuration member at all, so the instructions and
        // the rating scale a read can be asked to withhold are not in a listing.
        assert!(
            entry.get("evaluatorConfig").is_none(),
            "case {case:?}: expected the entry to carry no evaluatorConfig, got {entry}"
        );

        // Every member the entry reports is the one the evaluator's own read reports. The two
        // instants are left out of this comparison: the nested entry renders them as epoch
        // seconds where the read renders the `Timestamp` as an RFC 3339 string, which is the
        // generated schema of a nested shape and not this listing.
        let read = send(&router, "GET", &format!("/evaluators/{id}"), None).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: expected GetEvaluator to answer, got {} ({})",
            read.status, read.body
        );
        for member in [
            "evaluatorId",
            "evaluatorArn",
            "evaluatorName",
            "description",
            "evaluatorType",
            "provider",
            "level",
            "status",
            "lockedForModification",
            "kmsKeyArn",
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
}

#[tokio::test]
async fn an_evaluator_an_online_evaluation_holds_is_listed_as_locked() {
    let router = router();
    // The lock is "whether the evaluator is locked for modification due to being referenced
    // by active online evaluation configurations"
    // (`smithy_query(query="doc",shape="EvaluatorSummary",member="lockedForModification")`),
    // so the rows differ in whether the configuration naming the evaluator is running.
    let rows = [
        (
            "an evaluator a running online evaluation names",
            "lockedJudge",
            "runningConfig",
            true,
            true,
        ),
        (
            "an evaluator only a stopped online evaluation names",
            "stoppedJudge",
            "stoppedConfig",
            false,
            false,
        ),
        (
            "an evaluator no online evaluation names",
            "unreferencedJudge",
            "",
            false,
            false,
        ),
    ];

    for (case, evaluator_name, config_name, running, locked) in rows {
        let id = create_named(&router, evaluator_name).await;
        if !config_name.is_empty() {
            let config = send(
                &router,
                "POST",
                "/online-evaluation-configs/create",
                Some(&json!({
                    "onlineEvaluationConfigName": config_name,
                    "rule": {"samplingConfig": {"samplingPercentage": 10.0}},
                    "dataSourceConfig": {"cloudWatchLogs": {
                        "serviceNames": ["agentservice"],
                        "logGroupNames": ["/aws/agentcore/listing"]
                    }},
                    "evaluators": [{"evaluatorId": id}],
                    "evaluationExecutionRoleArn": EXECUTION_ROLE,
                    "enableOnCreate": running
                })),
            )
            .await;
            assert_eq!(
                config.status, 202,
                "case {case:?}: expected HTTP 202 from CreateOnlineEvaluationConfig, got {} ({})",
                config.status, config.body
            );
        }

        let listed = list(&router, "").await;
        let entry = listed_entry(&listed.body, &id);
        assert_eq!(
            entry.get("lockedForModification"),
            Some(&json!(locked)),
            "case {case:?}: expected the entry to report the lock the configuration store \
             makes true, got {entry}"
        );
    }
}

#[tokio::test]
async fn an_evaluator_the_clock_removed_is_not_listed() {
    let router = router();
    let case = "a deleted evaluator, before and after the clock owes its removal";
    let kept = create_named(&router, "keptEvaluator").await;
    let deleted = create_named(&router, "deletedEvaluator").await;

    let answer = send(&router, "DELETE", &format!("/evaluators/{deleted}"), None).await;
    assert_eq!(
        answer.status, 202,
        "case {case:?}: expected HTTP 202 from DeleteEvaluator, got {} ({})",
        answer.status, answer.body
    );
    // While the deletion is still under way the evaluator is still listed, reporting what it
    // is doing: a caller polling the listing sees the transition rather than a resource that
    // vanished at the instant it asked.
    let listed = list(&router, "").await;
    let deleting = listed_entry(&listed.body, &deleted);
    assert_eq!(
        text(&deleting, "status"),
        "DELETING",
        "case {case:?}: expected the accepted deletion to be reported on the entry, got {}",
        listed.body
    );

    // Once the clock owes the removal the evaluator is gone from the listing, and the one that
    // was not deleted is still there.
    poll_until(case, "the listing to drop the deleted evaluator", || async {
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
        "case {case:?}: expected only the evaluator that was not deleted, got {}",
        listed.body
    );
}

#[tokio::test]
async fn a_token_this_service_did_not_issue_is_refused() {
    let router = router();
    let case = "a nextToken no page of this service handed out";
    create_named(&router, "tokenedEvaluator").await;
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

#[tokio::test]
async fn a_page_size_outside_the_modelled_range_is_refused() {
    let router = router();
    create_named(&router, "boundedEvaluator").await;
    // `maxResults` has the modelled range 1..100: each published bound is served and one past
    // it is refused.
    let rows = [
        ("the lowest page size the range admits", 1, 200),
        ("the highest page size the range admits", MAX_PAGE_SIZE, 200),
        ("one below the range's minimum", 0, 400),
        ("one above the range's maximum", MAX_PAGE_SIZE + 1, 400),
    ];
    for (case, max_results, expected) in rows {
        let answer = list(&router, &format!("?maxResults={max_results}")).await;
        assert_eq!(
            answer.status, expected,
            "case {case:?}: expected HTTP {expected} for maxResults={max_results}, got {} ({})",
            answer.status, answer.body
        );
        if expected == 400 {
            assert_eq!(
                error_code(&answer.body),
                "ValidationException",
                "case {case:?}: expected the modelled ValidationException, got {}",
                answer.body
            );
        }
    }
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
