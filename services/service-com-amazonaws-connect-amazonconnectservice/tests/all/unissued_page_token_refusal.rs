// SPDX-License-Identifier: CC0-1.0

//! HOW every paginated operation of this service refuses a `NextToken` that names no position in
//! its scan, driven over HTTP through the same `MultiServiceRouter` the emulator serves with.
//!
//! RULE under test: a page token this service never issued names no position to resume from, so
//! the request is refused HTTP 400 — under the operation's modelled invalid-PARAMETER shape,
//! because a cursor is a parameter the operation cannot act on, or under its modelled
//! invalid-REQUEST shape on the operations whose model declares no invalid-parameter one — with
//! the one fixed sentence Amazon Connect states for that cause, which tells the caller that the
//! value to send is the `NextToken` of the previous response and quotes neither the rejected token
//! nor any other value the request carried.
//!
//! The suite is driven over a TABLE spanning what the rule generalises over: the operation (eleven
//! of them, across both metric endpoints, the listings of an instance's resources, the listing of
//! the instances themselves and the phone-number search), where the token travels (a query
//! parameter or the request body), and the form a token that names no position takes (text no
//! cursor of this service is, an odd hex length, hex that decodes to no cursor at all, and a
//! well-formed cursor of a scan other than the one it is sent to).

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::state::{
    self as connect_state, INVALID_NEXT_TOKEN_MESSAGE, METRIC_WINDOW_INTERVAL,
};

use super::harness::{connect_managed, Answer, Connect};

/// The two modelled 400s a paginated operation of this service refuses a page token with, named
/// as the wire names them.
const INVALID_PARAMETER_SHAPE: &str = "InvalidParameterException";
/// See [`INVALID_PARAMETER_SHAPE`].
const INVALID_REQUEST_SHAPE: &str = "InvalidRequestException";

/// The error shape the framework's own constraint report would name, which this model declares for
/// no operation of this service: no refusal here may carry it.
const UNMODELLED_SHAPE: &str = "ValidationException";

/// One paginated operation of this service, as a request that carries `token` as its page token.
struct Paginated {
    /// The operation's name, for the case label.
    operation: &'static str,
    method: &'static str,
    /// The request's URI, with the token already placed where that operation binds it.
    uri: String,
    /// The request's body, for an operation whose token travels in one.
    body: Option<Value>,
    /// The modelled 400 this operation's own error set makes the refusal
    /// (`smithy_query(query="operation",operation="...")`): the invalid-parameter shape, except on
    /// the operations whose errors do not include it.
    shape: &'static str,
}

/// Whole seconds since the epoch.
fn epoch_seconds(at: SystemTime) -> u64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .expect("an instant after the epoch")
        .as_secs()
}

/// The newest instant on the five-minute interval that is not in the future, so the historical
/// window below is one that endpoint reports over whenever this suite runs.
fn anchor() -> u64 {
    let interval = METRIC_WINDOW_INTERVAL.as_secs();
    epoch_seconds(SystemTime::now()) / interval * interval
}

/// A `Filters` naming the queue `queue_id`, which both metric endpoints require.
fn one_queue(queue_id: &str) -> Value {
    json!({ "Queues": [queue_id] })
}

/// Every paginated operation of this service, each as a request carrying `token` as its page
/// token and otherwise complete, so the only thing any of them can refuse is the token.
fn paginated_operations(instance_id: &str, queue_id: &str, token: &str) -> Vec<Paginated> {
    let start = anchor() - METRIC_WINDOW_INTERVAL.as_secs();
    let end = anchor();
    vec![
        Paginated {
            operation: "GetMetricData",
            method: "POST",
            uri: format!("/metrics/historical/{instance_id}"),
            body: Some(json!({
                "StartTime": start,
                "EndTime": end,
                "Filters": one_queue(queue_id),
                "Groupings": ["QUEUE"],
                "HistoricalMetrics": [
                    { "Name": "CONTACTS_QUEUED", "Statistic": "SUM", "Unit": "COUNT" },
                ],
                "NextToken": token,
            })),
            shape: INVALID_PARAMETER_SHAPE,
        },
        Paginated {
            operation: "GetCurrentMetricData",
            method: "POST",
            uri: format!("/metrics/current/{instance_id}"),
            body: Some(json!({
                "Filters": one_queue(queue_id),
                "Groupings": ["QUEUE"],
                "CurrentMetrics": [{ "Name": "CONTACTS_IN_QUEUE", "Unit": "COUNT" }],
                "NextToken": token,
            })),
            shape: INVALID_PARAMETER_SHAPE,
        },
        Paginated {
            operation: "ListQueues",
            method: "GET",
            uri: format!("/queues-summary/{instance_id}?nextToken={token}"),
            body: None,
            shape: INVALID_PARAMETER_SHAPE,
        },
        Paginated {
            operation: "ListHoursOfOperations",
            method: "GET",
            uri: format!("/hours-of-operations-summary/{instance_id}?nextToken={token}"),
            body: None,
            shape: INVALID_PARAMETER_SHAPE,
        },
        Paginated {
            operation: "ListContactFlows",
            method: "GET",
            uri: format!("/contact-flows-summary/{instance_id}?nextToken={token}"),
            body: None,
            shape: INVALID_PARAMETER_SHAPE,
        },
        Paginated {
            operation: "ListInstanceAttributes",
            method: "GET",
            uri: format!("/instance/{instance_id}/attributes?nextToken={token}"),
            body: None,
            shape: INVALID_PARAMETER_SHAPE,
        },
        Paginated {
            operation: "ListInstanceStorageConfigs",
            method: "GET",
            uri: format!(
                "/instance/{instance_id}/storage-configs\
                 ?resourceType=CHAT_TRANSCRIPTS&nextToken={token}"
            ),
            body: None,
            shape: INVALID_PARAMETER_SHAPE,
        },
        Paginated {
            operation: "ListAttachedFilesConfigurations",
            method: "GET",
            uri: format!("/attached-files-configurations/{instance_id}?nextToken={token}"),
            body: None,
            shape: INVALID_PARAMETER_SHAPE,
        },
        Paginated {
            operation: "ListTestCaseExecutions",
            method: "GET",
            uri: format!("/test-case-executions/{instance_id}?nextToken={token}"),
            body: None,
            shape: INVALID_PARAMETER_SHAPE,
        },
        Paginated {
            operation: "SearchAvailablePhoneNumbers",
            method: "POST",
            uri: "/phone-number/search-available".to_string(),
            body: Some(json!({
                "InstanceId": instance_id,
                "PhoneNumberCountryCode": "US",
                "PhoneNumberType": "TOLL_FREE",
                "NextToken": token,
            })),
            shape: INVALID_PARAMETER_SHAPE,
        },
        // The two operations whose modelled error set carries no `InvalidParameterException`
        // (`smithy_query(query="operation",operation="ListInstances,ListIntegrationAssociations")`
        // -> InternalServiceException, InvalidRequestException, ...): the same cause in the same
        // sentence, under the 400 their own model does declare.
        Paginated {
            operation: "ListInstances",
            method: "GET",
            uri: format!("/instance?nextToken={token}"),
            body: None,
            shape: INVALID_REQUEST_SHAPE,
        },
        Paginated {
            operation: "ListIntegrationAssociations",
            method: "GET",
            uri: format!("/instance/{instance_id}/integration-associations?nextToken={token}"),
            body: None,
            shape: INVALID_REQUEST_SHAPE,
        },
    ]
}

/// The text of a refusal, under whichever key the operation's own plane carries it: the model
/// declares `Message` on every error shape, and the operations the newer plane serves report it
/// under the lowercase `message` instead (`crate::service::wire`, pinned by its own suite). WHICH
/// key an operation uses is not what this suite is about, so both are read and the sentence is
/// what is asserted.
fn modelled_message(answer: &Answer) -> Option<&str> {
    answer
        .body
        .get("Message")
        .or_else(|| answer.body.get("message"))
        .and_then(Value::as_str)
}

/// RULE: a `NextToken` this service never issued is refused HTTP 400 with Amazon Connect's one
/// fixed invalid-NextToken sentence, under the invalid-parameter shape the operation models — or
/// under its invalid-request shape where its model declares no invalid-parameter one — by every
/// paginated operation of this service, whichever form the token took and wherever it travelled.
#[tokio::test]
async fn an_unissued_page_token_is_the_one_invalid_next_token_refusal() {
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("page-tokens")).await;
    let (queue_id, _) = connect.born_queue(&instance_id).await;

    // (case, the token sent). The rows span the forms a value that names no position in a scan
    // takes: text that is no cursor of this service at all, an odd hex length, hex that decodes
    // to bytes which are no text, and hex whose single byte opens a character it never completes.
    let tokens: Vec<(&str, String)> = vec![
        ("text no cursor of this service is", "not-a-token".to_string()),
        ("an odd hex length", "abc".to_string()),
        ("hex that decodes to no cursor", "ffff".to_string()),
        ("hex opening a character it never completes", "c3".to_string()),
    ];

    for (token_case, token) in tokens {
        for request in paginated_operations(&instance_id, &queue_id, &token) {
            let Paginated {
                operation,
                method,
                uri,
                body,
                shape,
            } = request;
            let case = format!("{operation} with {token_case}");
            let answer = connect.send_answer(method, &uri, body).await;
            assert_eq!(
                answer.status, 400,
                "case {case:?}: expected HTTP 400, got {} {}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error_code, shape,
                "case {case:?}: expected {shape}, got {:?} {}",
                answer.error_code, answer.body
            );
            assert!(
                !answer.error_code.contains(UNMODELLED_SHAPE),
                "case {case:?}: {UNMODELLED_SHAPE} is no shape of this service, got {:?}",
                answer.error_code
            );
            assert_eq!(
                modelled_message(&answer),
                Some(INVALID_NEXT_TOKEN_MESSAGE),
                "case {case:?}: expected the invalid-NextToken sentence, got {}",
                answer.body
            );
            assert!(
                !answer.body.to_string().contains(token.as_str()),
                "case {case:?}: the refusal quotes no value the request carried, got {}",
                answer.body
            );
        }
    }
}

/// RULE, the same rule from the other side: a token one of these operations ISSUED resumes its own
/// scan, so the refusal above is about a token that names no position rather than about carrying a
/// `NextToken` at all — and the token of one scan still names no position in another's.
#[tokio::test]
async fn a_token_a_scan_issued_resumes_that_scan_and_no_other() {
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("page-walk")).await;

    // Two hours of operation beside the one the instance was born with, so the listing holds
    // more rows than a one-row page can carry.
    for name in ["Early", "Late"] {
        connect
            .hours_of_operation_arn(
                &instance_id,
                json!({
                    "Name": name,
                    "TimeZone": "UTC",
                    "Config": [{
                        "Day": "MONDAY",
                        "StartTime": { "Hours": 8, "Minutes": 0 },
                        "EndTime": { "Hours": 17, "Minutes": 0 },
                    }],
                }),
            )
            .await;
    }

    let first = connect
        .send_answer(
            "GET",
            &format!("/hours-of-operations-summary/{instance_id}?maxResults=1"),
            None,
        )
        .await;
    assert_eq!(
        first.status, 200,
        "case the first page: got {} {}",
        first.status, first.body
    );
    let token = first.body["NextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a truncated page carries a NextToken, got {}", first.body))
        .to_string();

    let resumed = connect
        .send_answer(
            "GET",
            &format!("/hours-of-operations-summary/{instance_id}?maxResults=1&nextToken={token}"),
            None,
        )
        .await;
    assert_eq!(
        resumed.status, 200,
        "case the page the token names: expected it to resume, got {} {}",
        resumed.status, resumed.body
    );
    assert_ne!(
        resumed.body["HoursOfOperationSummaryList"][0]["Id"],
        first.body["HoursOfOperationSummaryList"][0]["Id"],
        "case the page the token names: expected the row after the first, got {}",
        resumed.body
    );

    // That same token names no position in a METRIC report, whose token also carries the
    // parameters it was issued for, so it is refused there in the one sentence rather than read
    // as a restart from the beginning.
    let (queue_id, _) = connect.born_queue(&instance_id).await;
    let elsewhere = connect
        .send_answer(
            "POST",
            &format!("/metrics/current/{instance_id}"),
            Some(json!({
                "Filters": one_queue(&queue_id),
                "Groupings": ["QUEUE"],
                "CurrentMetrics": [{ "Name": "CONTACTS_IN_QUEUE", "Unit": "COUNT" }],
                "NextToken": token,
            })),
        )
        .await;
    assert_eq!(
        (elsewhere.status, elsewhere.error_code.as_str()),
        (400, INVALID_PARAMETER_SHAPE),
        "case one scan's token sent to a metric report: expected HTTP 400 \
         {INVALID_PARAMETER_SHAPE}, got {} {}",
        elsewhere.status,
        elsewhere.body
    );
    assert_eq!(
        modelled_message(&elsewhere),
        Some(INVALID_NEXT_TOKEN_MESSAGE),
        "case one scan's token sent to a metric report: expected the invalid-NextToken sentence, \
         got {}",
        elsewhere.body
    );
}

/// RULE: a metric report's token also names the PARAMETERS it was issued for — "Subsequent
/// requests that use the token must use the same request parameters as the request that generated
/// the token" — and the five minutes it lives for, so a token repeated with other parameters, and
/// one whose window has passed, name no position either and are refused in the same one sentence.
#[tokio::test]
async fn a_metric_token_names_the_parameters_it_was_issued_for() {
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("metric-token")).await;
    let (queue_id, _) = connect.born_queue(&instance_id).await;

    let body = |max_results: i32| {
        json!({
            "Filters": one_queue(&queue_id),
            "Groupings": ["QUEUE"],
            "CurrentMetrics": [{ "Name": "CONTACTS_IN_QUEUE", "Unit": "COUNT" }],
            "MaxResults": max_results,
        })
    };
    let uri = format!("/metrics/current/{instance_id}");

    // The report of an instance holding no contact has no page beyond its first, so no token of
    // its own; the token a report DOES issue is the one the historical suite beside this walks.
    // What this row pins is the other half: a token built the way this service builds them, for
    // parameters other than the ones the request now carries, names no position in THIS report.
    let issued = connect_state::issue_metric_page_token(
        "QUEUE-1",
        "a-digest-of-other-parameters",
        SystemTime::now(),
    );
    let mut repeated = body(1);
    repeated["NextToken"] = json!(issued);
    let answer = connect.send_answer("POST", &uri, Some(repeated)).await;
    assert_eq!(
        (answer.status, answer.error_code.as_str()),
        (400, INVALID_PARAMETER_SHAPE),
        "case a token issued for other parameters: expected HTTP 400 {INVALID_PARAMETER_SHAPE}, \
         got {} {}",
        answer.status,
        answer.body
    );
    assert_eq!(
        modelled_message(&answer),
        Some(INVALID_NEXT_TOKEN_MESSAGE),
        "case a token issued for other parameters: expected the invalid-NextToken sentence, got {}",
        answer.body
    );

    // A token whose own five minutes have passed names no position either: it is built here with
    // an issue instant that far in the past rather than by waiting for the clock.
    let digest = "a-digest-of-other-parameters";
    let stale = connect_state::issue_metric_page_token(
        "QUEUE-1",
        digest,
        SystemTime::now() - connect_state::METRIC_PAGE_TOKEN_TTL - Duration::from_secs(1),
    );
    let mut expired = body(1);
    expired["NextToken"] = json!(stale);
    let answer = connect.send_answer("POST", &uri, Some(expired)).await;
    assert_eq!(
        modelled_message(&answer),
        Some(INVALID_NEXT_TOKEN_MESSAGE),
        "case a token past its five minutes: expected the invalid-NextToken sentence, got {}",
        answer.body
    );

    // And the same request without any token at all is answered, so none of the above is a
    // refusal of pagination itself.
    let answered = connect.send_answer("POST", &uri, Some(body(1))).await;
    assert_eq!(
        answered.status, 200,
        "case no token at all: expected the report, got {} {}",
        answered.status, answered.body
    );
}
