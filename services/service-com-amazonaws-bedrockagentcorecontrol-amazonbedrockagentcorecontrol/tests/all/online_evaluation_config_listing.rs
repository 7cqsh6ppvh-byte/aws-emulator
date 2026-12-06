// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `ListOnlineEvaluationConfigs`.
//!
//! Every test drives the service the way the router does: an `http::Request` through
//! [`MultiServiceRouter::dispatch`], so the wire protocol (`restJson1`), the boundary
//! constraint validation and the handler are all exercised. The store is the one shared
//! engine, so what `CreateOnlineEvaluationConfig` writes is what the listing reads.
//!
//! The rule under test: the listing reports every online evaluation configuration the account
//! still holds, each summarised from that configuration's own stored record — so the listing
//! cannot disagree with `GetOnlineEvaluationConfig` — in one deterministic order, cut into
//! pages of at most `maxResults` entries that resume exactly where the previous page ended,
//! and a configuration whose accepted deletion the clock has made due is reported no more.
//!
//! Sources: `smithy_query(query="operation", operation="ListOnlineEvaluationConfigs")` for the
//! binding and `maxResults`' 1..100 range, and
//! `smithy_query(query="shape", shape="OnlineEvaluationConfigSummary")` for the members a
//! summary carries. The sibling suite `online_evaluation_config_lifecycle.rs` pins what a
//! create persists and what a read reports.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The region the rows sign for.
const REGION: &str = "us-east-1";

/// How long a poll for a clock-owed transition keeps looking, and how long it waits between
/// looks. Generous: the condition is what the test waits for, not a duration.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);
const SETTLE_POLL: Duration = Duration::from_millis(50);

/// The published bounds of `maxResults` (range 1..100).
const MAX_RESULTS_MIN: i64 = 1;
const MAX_RESULTS_MAX: i64 = 100;

/// An IAM role ARN inside `RoleArn`'s pattern
/// `^arn:aws(-[^:]+)?:iam::([0-9]{12})?:role/.+$`.
const EXECUTION_ROLE: &str = "arn:aws:iam::000000000000:role/AgentCoreEvaluation";

/// Every member `OnlineEvaluationConfigSummary` declares. Each is reported off the
/// configuration's own record, so the listing's summary and `GetOnlineEvaluationConfig`'s
/// response must agree member for member.
const SUMMARY_MEMBERS: [&str; 11] = [
    "onlineEvaluationConfigArn",
    "onlineEvaluationConfigId",
    "onlineEvaluationConfigName",
    "description",
    "status",
    "executionStatus",
    "createdAt",
    "updatedAt",
    "failureReason",
    "insights",
    "clusteringConfig",
];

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

async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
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
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// `CreateOnlineEvaluationConfig`: `POST /online-evaluation-configs/create`.
async fn create_config(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    send(router, "POST", "/online-evaluation-configs/create", Some(body)).await
}

/// `GetOnlineEvaluationConfig`: `GET /online-evaluation-configs/{onlineEvaluationConfigId}`.
async fn get_config(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    send(
        router,
        "GET",
        &format!("/online-evaluation-configs/{id}"),
        None,
    )
    .await
}

/// `DeleteOnlineEvaluationConfig`:
/// `DELETE /online-evaluation-configs/{onlineEvaluationConfigId}`.
async fn delete_config(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    send(
        router,
        "DELETE",
        &format!("/online-evaluation-configs/{id}"),
        None,
    )
    .await
}

/// `ListOnlineEvaluationConfigs`: `POST /online-evaluation-configs`, with `maxResults` and
/// `nextToken` on the query string and no body members at all.
async fn list_configs(
    router: &MultiServiceRouter,
    max_results: Option<i64>,
    next_token: Option<&str>,
) -> (u16, Value) {
    let mut query = Vec::new();
    if let Some(max) = max_results {
        query.push(format!("maxResults={max}"));
    }
    if let Some(token) = next_token {
        query.push(format!("nextToken={token}"));
    }
    let uri = if query.is_empty() {
        "/online-evaluation-configs".to_string()
    } else {
        format!("/online-evaluation-configs?{}", query.join("&"))
    };
    send(router, "POST", &uri, None).await
}

/// The error code `restJson1` puts in `__type`.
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

/// The `onlineEvaluationConfigs` of a listing response as a vector.
fn summaries(body: &Value) -> Vec<Value> {
    body["onlineEvaluationConfigs"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The `onlineEvaluationConfigId`s a listing reports, in the order it reported them.
fn listed_ids(body: &Value) -> Vec<String> {
    summaries(body)
        .iter()
        .map(|summary| text(summary, "onlineEvaluationConfigId"))
        .collect()
}

/// The CloudWatch Logs data source a configuration reads agent traces from, as the one
/// `DataSourceConfig` union member the model declares.
fn cloud_watch_logs(service: &str) -> Value {
    json!({"cloudWatchLogs": {
        "serviceNames": [service],
        "logGroupNames": [format!("/aws/agentcore/{service}")]
    }})
}

/// A create carrying the members the model requires, named `name`.
fn create_body(name: &str) -> Value {
    json!({
        "onlineEvaluationConfigName": name,
        "rule": {"samplingConfig": {"samplingPercentage": 10.0}},
        "dataSourceConfig": cloud_watch_logs("agentservice"),
        "evaluators": [{"evaluatorId": "Builtin.Correctness"}],
        "evaluationExecutionRoleArn": EXECUTION_ROLE,
        "enableOnCreate": false
    })
}

/// Create a configuration and hand back its `onlineEvaluationConfigId`.
async fn created_id(router: &MultiServiceRouter, body: &Value) -> String {
    let (status, created) = create_config(router, body).await;
    assert_eq!(
        status, 202,
        "case {body}: expected HTTP 202 from CreateOnlineEvaluationConfig, got {status} \
         ({created})"
    );
    text(&created, "onlineEvaluationConfigId")
}

/// Look again until the configuration reports `ACTIVE`, which is the transition the clock owes
/// a create: the condition is what is waited for, never an elapsed span.
async fn settled(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let started = Instant::now();
    loop {
        let (status, fetched) = get_config(router, id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the read of {id} is served while polling for ACTIVE, got {status} \
             ({fetched})"
        );
        if text(&fetched, "status") == "ACTIVE" {
            return fetched;
        }
        assert!(
            started.elapsed() < SETTLE_DEADLINE,
            "case {case:?}: {id} never reported ACTIVE, last read {fetched}"
        );
        tokio::time::sleep(SETTLE_POLL).await;
    }
}

/// The creates the listing spans: configurations differing in the optional members they carry,
/// which evaluation subject they name, whether the evaluation starts running, and the length of
/// the name (`EvaluationConfigName` is `^[a-zA-Z][a-zA-Z0-9_]{0,47}$`, so one letter and 48
/// characters are its bounds).
fn create_rows() -> Vec<(&'static str, Value)> {
    vec![
        ("only the required members", create_body("plainListedConfig")),
        (
            "a described configuration whose evaluation starts running",
            json!({
                "onlineEvaluationConfigName": "runningListedConfig",
                "description": "the configuration the suite reads back",
                "rule": {"samplingConfig": {"samplingPercentage": 100.0}},
                "dataSourceConfig": cloud_watch_logs("checkout"),
                "evaluators": [{"evaluatorId": "Builtin.Helpfulness"}],
                "evaluationExecutionRoleArn": EXECUTION_ROLE,
                "enableOnCreate": true
            }),
        ),
        (
            "a configuration evaluated through insights rather than evaluators, clustered \
             periodically",
            json!({
                "onlineEvaluationConfigName": "insightListedConfig",
                "rule": {"samplingConfig": {"samplingPercentage": 0.01}},
                "dataSourceConfig": cloud_watch_logs("support"),
                "insights": [{"insightId": "Builtin.TopicClustering"}],
                // `ClusteringFrequency`'s values are DAILY | WEEKLY | MONTHLY, and the list
                // holds at most three of them, each once.
                "clusteringConfig": {"frequencies": ["DAILY", "MONTHLY"]},
                "evaluationExecutionRoleArn": EXECUTION_ROLE,
                "enableOnCreate": false
            }),
        ),
        ("a one-letter name", create_body("c")),
        (
            "the longest name the model admits",
            create_body(&format!("n{}", "A".repeat(47))),
        ),
        (
            "a name carrying underscores and digits",
            create_body("config_2_traces"),
        ),
    ]
}

/// Every configuration the account holds is listed, each summarised from its own record: the
/// listing's entry and `GetOnlineEvaluationConfig`'s response agree on every member of
/// `OnlineEvaluationConfigSummary`, and the page is ordered and carries no leftover token.
#[tokio::test]
async fn every_config_is_listed_as_the_summary_its_own_read_reports() {
    let router = router();

    let rows = create_rows();
    let mut ids = Vec::new();
    for (case, body) in &rows {
        let (status, created) = create_config(&router, body).await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected HTTP 202 from CreateOnlineEvaluationConfig, got {status} \
             ({created})"
        );
        ids.push(text(&created, "onlineEvaluationConfigId"));
    }
    // Every configuration is settled before the comparison, so the status a summary and a read
    // report is the one the clock has already made due for both rather than either side of a
    // transition falling between the two calls.
    for id in &ids {
        settled(&router, "the whole listing", id).await;
    }

    let (status, listed) = list_configs(&router, None, None).await;
    assert_eq!(
        status, 200,
        "case \"the whole listing\": expected HTTP 200 from ListOnlineEvaluationConfigs, got \
         {status} ({listed})"
    );
    let entries = summaries(&listed);
    assert_eq!(
        entries.len(),
        ids.len(),
        "case \"the whole listing\": expected one summary per created configuration ({}), got \
         {} ({listed})",
        ids.len(),
        entries.len()
    );
    assert!(
        listed["nextToken"].is_null(),
        "case \"the whole listing\": a page holding every configuration carries no nextToken, \
         got {}",
        listed["nextToken"]
    );

    let reported = listed_ids(&listed);
    let mut ordered = reported.clone();
    ordered.sort();
    assert_eq!(
        reported, ordered,
        "case \"the whole listing\": expected the configurations in ascending \
         onlineEvaluationConfigId order, got {reported:?}"
    );

    for ((case, _), id) in rows.iter().zip(&ids) {
        let summary = entries
            .iter()
            .find(|entry| &text(entry, "onlineEvaluationConfigId") == id)
            .unwrap_or_else(|| {
                panic!("case {case:?}: configuration {id} is missing from {listed}")
            });
        let (status, fetched) = get_config(&router, id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from GetOnlineEvaluationConfig, got {status} \
             ({fetched})"
        );
        for member in SUMMARY_MEMBERS {
            assert_eq!(
                summary.get(member).cloned().unwrap_or(Value::Null),
                fetched.get(member).cloned().unwrap_or(Value::Null),
                "case {case:?}: the summary's {member} must be what GetOnlineEvaluationConfig \
                 reports ({}), got {}",
                fetched.get(member).cloned().unwrap_or(Value::Null),
                summary.get(member).cloned().unwrap_or(Value::Null)
            );
        }
    }
}

/// An account holding no configurations lists an empty page: `onlineEvaluationConfigs` is
/// required, so it is present and empty, and nothing is left over to resume from.
#[tokio::test]
async fn an_account_holding_no_configs_lists_an_empty_page() {
    let router = router();

    for (case, max_results) in [
        ("no maxResults", None),
        ("the smallest page the model admits", Some(MAX_RESULTS_MIN)),
        ("the largest page the model admits", Some(MAX_RESULTS_MAX)),
    ] {
        let (status, listed) = list_configs(&router, max_results, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from ListOnlineEvaluationConfigs, got {status} \
             ({listed})"
        );
        assert_eq!(
            listed["onlineEvaluationConfigs"],
            json!([]),
            "case {case:?}: expected the required onlineEvaluationConfigs present and empty, \
             got {}",
            listed["onlineEvaluationConfigs"]
        );
        assert!(
            listed["nextToken"].is_null(),
            "case {case:?}: an empty listing carries no nextToken, got {}",
            listed["nextToken"]
        );
    }
}

/// A page holds at most `maxResults` entries and the `nextToken` it hands back resumes exactly
/// where it ended: for every page size, walking the pages reports each configuration once, in
/// the order the single unpaged listing reports them.
#[tokio::test]
async fn pages_hold_at_most_max_results_entries_and_resume_where_they_ended() {
    let router = router();

    let names = [
        "pagedA", "pagedB", "pagedC", "pagedD", "pagedE", "pagedF", "pagedG",
    ];
    for name in names {
        created_id(&router, &create_body(name)).await;
    }

    let (status, whole) = list_configs(&router, None, None).await;
    assert_eq!(
        status, 200,
        "case \"the unpaged listing\": expected HTTP 200, got {status} ({whole})"
    );
    let expected = listed_ids(&whole);
    assert_eq!(
        expected.len(),
        names.len(),
        "case \"the unpaged listing\": expected {} configurations, got {} ({whole})",
        names.len(),
        expected.len()
    );

    // One row per page size: smaller than, equal to and larger than the number of
    // configurations held, so a page that leaves something over, one that ends exactly on the
    // last configuration and one that holds them all are all walked.
    for page_size in [1_i64, 2, 3, 6, 7, 8] {
        let case = format!("maxResults={page_size}");
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0;
        loop {
            let (status, page) = list_configs(&router, Some(page_size), token.as_deref()).await;
            assert_eq!(
                status, 200,
                "case {case:?} (page {pages}): expected HTTP 200, got {status} ({page})"
            );
            let ids = listed_ids(&page);
            assert!(
                i64::try_from(ids.len()).unwrap_or(i64::MAX) <= page_size,
                "case {case:?} (page {pages}): a page holds at most {page_size} entries, got \
                 {} ({page})",
                ids.len()
            );
            walked.extend(ids);
            pages += 1;
            assert!(
                pages <= names.len() + 1,
                "case {case:?}: the walk must terminate, got {pages} pages and {walked:?}"
            );
            match page["nextToken"].as_str() {
                Some(next) => token = Some(next.to_string()),
                None => break,
            }
        }
        assert_eq!(
            walked, expected,
            "case {case:?}: the pages must concatenate to the unpaged listing {expected:?}, got \
             {walked:?}"
        );
    }
}

/// `maxResults` outside its published range (1..100) is refused at the boundary with the
/// modelled 400, and each published bound itself is served.
#[tokio::test]
async fn max_results_outside_the_published_range_is_refused() {
    let router = router();
    created_id(&router, &create_body("boundedConfig")).await;

    // (case, maxResults, expected status)
    let rows: [(&str, i64, u16); 4] = [
        ("one below the published minimum", MAX_RESULTS_MIN - 1, 400),
        ("the published minimum", MAX_RESULTS_MIN, 200),
        ("the published maximum", MAX_RESULTS_MAX, 200),
        ("one above the published maximum", MAX_RESULTS_MAX + 1, 400),
    ];

    for (case, max_results, expected_status) in rows {
        let (status, answered) = list_configs(&router, Some(max_results), None).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected HTTP {expected_status} for maxResults={max_results}, got \
             {status} ({answered})"
        );
        if expected_status == 200 {
            assert_eq!(
                summaries(&answered).len(),
                1,
                "case {case:?}: expected the one configuration held, got {answered}"
            );
        } else {
            assert_eq!(
                error_code(&answered),
                "ValidationException",
                "case {case:?}: expected ValidationException, got {} ({answered})",
                error_code(&answered)
            );
        }
    }
}

/// A `nextToken` this service did not issue is the modelled 400 naming the member, and a token
/// it DID issue resumes the walk.
#[tokio::test]
async fn a_next_token_this_service_did_not_issue_is_refused() {
    let router = router();
    let first = created_id(&router, &create_body("tokenConfigA")).await;
    let second = created_id(&router, &create_body("tokenConfigB")).await;

    for (case, token) in [
        ("a word outside the token's alphabet", "notatoken"),
        ("a pair of characters outside it", "zz"),
        ("a token truncated to an odd length", "616"),
    ] {
        let (status, answered) = list_configs(&router, None, Some(token)).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for nextToken={token:?}, got {status} ({answered})"
        );
        assert_eq!(
            error_code(&answered),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {} ({answered})",
            error_code(&answered)
        );
        assert_eq!(
            answered["fieldList"][0]["name"],
            json!("nextToken"),
            "case {case:?}: expected the refusal to name nextToken, got {}",
            answered["fieldList"]
        );
    }

    // The token the first page hands back resumes strictly after the configuration that page
    // ended on, so the two configurations are reported once each across the two pages.
    let (status, page) = list_configs(&router, Some(1), None).await;
    assert_eq!(
        status, 200,
        "case \"the first page\": expected HTTP 200, got {status} ({page})"
    );
    let token = page["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("case \"the first page\": expected a nextToken, got {page}"))
        .to_string();
    let (status, resumed) = list_configs(&router, Some(1), Some(&token)).await;
    assert_eq!(
        status, 200,
        "case \"the resumed page\": expected HTTP 200, got {status} ({resumed})"
    );
    let mut walked = listed_ids(&page);
    walked.extend(listed_ids(&resumed));
    let mut expected = vec![first, second];
    expected.sort();
    assert_eq!(
        walked, expected,
        "case \"the resumed page\": expected the two configurations once each, got {walked:?}"
    );
}

/// A configuration whose deletion has been accepted is still listed, in the status the deletion
/// put it in, until the removal the clock owes comes due; from then on the listing reports it no
/// more — the same rule `GetOnlineEvaluationConfig` reads it by.
#[tokio::test]
async fn a_deleted_config_leaves_the_listing_when_the_clock_removes_it() {
    let router = router();

    let doomed = created_id(&router, &create_body("doomedConfig")).await;
    let kept = created_id(&router, &create_body("keptConfig")).await;
    // The delete is accepted on a settled configuration, which is the state a caller deletes
    // one from.
    settled(&router, "the accepted deletion", &doomed).await;

    let (status, deleted) = delete_config(&router, &doomed).await;
    assert_eq!(
        (status, text(&deleted, "status").as_str()),
        (202, "DELETING"),
        "case \"the accepted deletion\": expected HTTP 202 and DELETING, got {status} \
         ({deleted})"
    );

    let (status, listed) = list_configs(&router, None, None).await;
    assert_eq!(
        status, 200,
        "case \"during the deletion\": expected HTTP 200, got {status} ({listed})"
    );
    let under_way = summaries(&listed)
        .into_iter()
        .find(|summary| text(summary, "onlineEvaluationConfigId") == doomed)
        .unwrap_or_else(|| {
            panic!("case \"during the deletion\": {doomed} is missing from {listed}")
        });
    assert_eq!(
        text(&under_way, "status"),
        "DELETING",
        "case \"during the deletion\": the listing reports the status the deletion put the \
         configuration in, got {}",
        text(&under_way, "status")
    );

    // Look again until the removal the clock owes has come due, which is what takes the
    // configuration out of the listing.
    let started = Instant::now();
    loop {
        let (status, listed) = list_configs(&router, None, None).await;
        assert_eq!(
            status, 200,
            "case \"past the removal\": expected HTTP 200, got {status} ({listed})"
        );
        if listed_ids(&listed) == vec![kept.clone()] {
            break;
        }
        assert!(
            started.elapsed() < SETTLE_DEADLINE,
            "case \"past the removal\": expected only {kept} to remain, last saw {listed}"
        );
        tokio::time::sleep(SETTLE_POLL).await;
    }
    let (status, fetched) = get_config(&router, &doomed).await;
    assert_eq!(
        status, 404,
        "case \"past the removal\": the removed configuration is the modelled 404, got {status} \
         ({fetched})"
    );
}
