// SPDX-License-Identifier: CC0-1.0

//! HOW this service refuses a request its own model rules out, driven over HTTP through the same
//! `MultiServiceRouter` the emulator serves with.
//!
//! RULE under test, in two halves:
//!
//! * THE BODY IT COULD NOT READ. A request that breaks a rule the MODEL states on a member the
//!   model binds to the request BODY — a member the shape requires and the request omitted, a
//!   value outside the set its member's enum declares (at any depth), a number outside a declared
//!   `@range`, a string outside a declared `@length` — never reaches the handler of an operation
//!   the gateway fronts (`src/service/wire.rs`'s `GATEWAY_READ_BODY_MEMBERS`): it is refused 400
//!   by that gateway, under its own error shape, with the one fixed sentence `Invalid request
//!   body` in a document that names no shape, and neither the member path nor the rejected value
//!   is reflected back. A member the URI binds is no body, and keeps the validation envelope.
//! * THE RULES THE SERVICE WORDS ITSELF. A rule Amazon Connect publishes its own sentence for is
//!   applied by the operation and answered in that sentence under a MODELLED Connect error shape,
//!   in the `Message` member the model declares: the number of dimensions a metric request may
//!   aggregate by (each endpoint with its own limit and its own sentence), and the filter list a
//!   v2 metric request narrows by — where a repeated key is named ahead of that list's own
//!   modelled bound, so a caller repeating a key is told to de-duplicate rather than to shorten.
//!
//! Each suite is driven over a TABLE spanning what its rule generalises over — the operation,
//! the member, the kind of rule broken, the depth it was broken at, the size of a list and which
//! of its entries repeats — rather than over the one recorded row.

use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::state::{
    GROUPINGS_MAXIMUM, GROUPINGS_V2_MAXIMUM, INVALID_FILTER_LIST_MESSAGE,
    INVALID_REQUEST_BODY_MESSAGE, TOO_MANY_GROUPINGS_V2_MESSAGE,
};

use super::harness::{connect_managed, Answer, Connect, ABSENT_ID};

/// The grouping values a row builds a list out of: the model's own set
/// (`smithy_query(query="shape",shape="Grouping")` -> QUEUE, CHANNEL, ROUTING_PROFILE,
/// ROUTING_STEP_EXPRESSION, AGENT_STATUS, SUBTYPE, VALIDATION_TEST_TYPE), asked of the service so
/// no second copy of the set lives here.
fn grouping_values() -> &'static [&'static str] {
    service_com_amazonaws_connect_amazonconnectservice::ops::types::GROUPING_VALUES
}

/// The error shape the gateway in front of this service's handlers names when it refuses a body it
/// could not read against the model. This model declares it for no operation, because it is that
/// gateway's own rather than one of the service's — asked of the shared module every REST front
/// door's refusal is worded by, so no second copy of the name lives here.
fn body_rejection_shape() -> &'static str {
    service_common::front_door::BAD_REQUEST_EXCEPTION
}

/// The modelled 400s a refusal this service's own handlers answer names.
const INVALID_REQUEST_SHAPE: &str = "InvalidRequestException";
/// See [`INVALID_REQUEST_SHAPE`].
const INVALID_PARAMETER_SHAPE: &str = "InvalidParameterException";

/// The error shape the framework's own constraint report would name, which this model declares
/// for no operation of this service: no refusal in this suite may carry it.
const UNMODELLED_SHAPE: &str = "ValidationException";

/// The lowercase wire key the plane in front of these operations carries a refusal's text under,
/// and the `Message` member the model declares — the two are asserted apart here, because WHICH
/// one a refusal uses is part of the rule.
fn wire_message(body: &Value) -> Option<&str> {
    body.get("message").and_then(Value::as_str)
}

/// See [`wire_message`].
fn modelled_message(body: &Value) -> Option<&str> {
    body.get("Message").and_then(Value::as_str)
}

/// A `Filters` structure naming one queue, which every metric request below carries so the only
/// rule a row breaks is the one it is about.
fn one_queue() -> Value {
    json!({ "Queues": [ABSENT_ID] })
}

/// A `CurrentMetrics` entry of the model's own vocabulary
/// (`smithy_query(query="shape",shape="CurrentMetricName,Unit")`).
fn current_metric() -> Value {
    json!([{ "Name": "AGENTS_ONLINE", "Unit": "COUNT" }])
}

/// A `HistoricalMetrics` entry of the model's own vocabulary
/// (`smithy_query(query="shape",shape="HistoricalMetricName,Statistic,Unit")`).
fn historical_metric() -> Value {
    json!([{ "Name": "CONTACTS_HANDLED", "Statistic": "SUM", "Unit": "COUNT" }])
}

/// An instant a metric window is bounded by: epoch seconds, the form restJson1 puts a modelled
/// `Timestamp` on the wire in. Fixed, because no row is about the window.
const WINDOW_START: i64 = 1_700_000_000;
/// See [`WINDOW_START`].
const WINDOW_END: i64 = 1_700_003_600;

/// `GetCurrentMetricData`: `POST /metrics/current/{InstanceId}`.
async fn current_metric_data(connect: &Connect, instance_id: &str, body: Value) -> Answer {
    connect
        .send_answer(
            "POST",
            &format!("/metrics/current/{instance_id}"),
            Some(body),
        )
        .await
}

/// `GetMetricData`: `POST /metrics/historical/{InstanceId}`.
async fn metric_data(connect: &Connect, instance_id: &str, body: Value) -> Answer {
    connect
        .send_answer(
            "POST",
            &format!("/metrics/historical/{instance_id}"),
            Some(body),
        )
        .await
}

/// `GetMetricDataV2`: `POST /metrics/data`.
async fn metric_data_v2(connect: &Connect, body: Value) -> Answer {
    connect.send_answer("POST", "/metrics/data", Some(body)).await
}

/// A complete `GetMetricDataV2` body whose `Filters` are built from `keys`, one filter per key.
fn metric_data_v2_body(keys: &[&str]) -> Value {
    let filters: Vec<Value> = keys
        .iter()
        .map(|key| json!({ "FilterKey": key, "FilterValues": [ABSENT_ID] }))
        .collect();
    json!({
        "ResourceArn": format!("arn:aws:connect:us-east-1:123456789012:instance/{ABSENT_ID}"),
        "StartTime": WINDOW_START,
        "EndTime": WINDOW_END,
        "Filters": filters,
        "Metrics": [{ "Name": "CONTACTS_HANDLED" }],
    })
}

/// RULE: a request that breaks a rule the model states is refused 400 by the plane in front of
/// the handler, with the one fixed sentence `Invalid request body` under that plane's own error
/// shape and in a document that names no shape — whichever member and whichever rule it was — and
/// the refusal discloses neither the member path nor the value the caller sent.
#[tokio::test]
async fn a_request_the_model_rules_out_is_the_fixed_body_rejection() {
    let connect = Connect::new();

    // (case, method, uri, body, the strings the refusal must NOT reflect back). The rows span
    // the kinds of rule a model states — an absent required member, a value outside an enum's
    // set at the top level and nested two deep inside a structure's list, a number outside a
    // `@range`, a list outside a `@length` — over four operations of two different planes, so
    // the rule is not read off one operation's one member.
    let rows: Vec<(&str, &str, String, Value, Vec<&str>)> = vec![
        (
            "a failure mode outside the enum's set",
            "POST",
            "/contact/start-contact-media-processing".to_string(),
            json!({
                "InstanceId": ABSENT_ID,
                "ContactId": ABSENT_ID,
                "ProcessorArn": "arn:aws:lambda:us-east-1:123456789012:function:processor",
                "FailureMode": "NOT_A_MODE",
            }),
            vec!["failureMode", "NOT_A_MODE", "DELIVER_UNPROCESSED_MESSAGE"],
        ),
        (
            "a channel outside the enum's set, nested inside the filter structure's list",
            "POST",
            format!("/metrics/current/{ABSENT_ID}"),
            json!({
                "Filters": { "Queues": [ABSENT_ID], "Channels": ["VOICE", "FAX"] },
                "CurrentMetrics": current_metric(),
            }),
            vec!["filters.channels", "FAX", "VOICE, CHAT"],
        ),
        (
            "no CurrentMetrics, which the shape requires",
            "POST",
            format!("/metrics/current/{ABSENT_ID}"),
            json!({ "Filters": one_queue() }),
            vec!["currentMetrics", "must not be null"],
        ),
        (
            "a page size below the range's minimum",
            "POST",
            format!("/metrics/current/{ABSENT_ID}"),
            json!({
                "Filters": one_queue(),
                "CurrentMetrics": current_metric(),
                "MaxResults": 0,
            }),
            vec!["maxResults", "greater than or equal to 1"],
        ),
        (
            "a page size above the range's maximum",
            "POST",
            format!("/metrics/current/{ABSENT_ID}"),
            json!({
                "Filters": one_queue(),
                "CurrentMetrics": current_metric(),
                "MaxResults": 101,
            }),
            vec!["maxResults", "less than or equal to 100"],
        ),
        (
            "no HistoricalMetrics, which the shape requires",
            "POST",
            format!("/metrics/historical/{ABSENT_ID}"),
            json!({
                "StartTime": WINDOW_START,
                "EndTime": WINDOW_END,
                "Filters": one_queue(),
            }),
            vec!["historicalMetrics", "must not be null"],
        ),
        (
            "no EndTime, which the shape requires",
            "POST",
            format!("/metrics/historical/{ABSENT_ID}"),
            json!({
                "StartTime": WINDOW_START,
                "Filters": one_queue(),
                "HistoricalMetrics": historical_metric(),
            }),
            vec!["endTime", "must not be null"],
        ),
        (
            "a next-page token shorter than its own bound",
            "POST",
            "/metrics/data".to_string(),
            {
                let mut body = metric_data_v2_body(&["QUEUE"]);
                body["NextToken"] = json!("");
                body
            },
            vec!["nextToken", "greater than or equal to 1"],
        ),
    ];

    for (case, method, uri, body, withheld) in rows {
        let answer = connect.send_answer(method, &uri, Some(body.clone())).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code,
            body_rejection_shape(),
            "case {case:?}: expected {}, got {:?} {}",
            body_rejection_shape(),
            answer.error_code,
            answer.body
        );
        assert!(
            !answer.error_code.contains(UNMODELLED_SHAPE),
            "case {case:?}: {UNMODELLED_SHAPE} is no shape of this service, got {:?}",
            answer.error_code
        );
        assert_eq!(
            wire_message(&answer.body),
            Some(INVALID_REQUEST_BODY_MESSAGE),
            "case {case:?}: expected the body-rejection sentence under the wire key, got {}",
            answer.body
        );
        assert!(
            answer.body.get("__type").is_none(),
            "case {case:?}: the gateway's document names no shape, got {}",
            answer.body
        );
        let rendered = answer.body.to_string();
        for needle in withheld {
            assert!(
                !rendered.contains(needle),
                "case {case:?}: the refusal must not reflect {needle:?} back, got {rendered}"
            );
        }
    }
}

/// RULE, the other half of the same split: a value the model rules out on a member the URI binds
/// is no BODY at all, so it is not the gateway's refusal — it keeps the validation envelope, which
/// names the member path and the rule it broke.
#[tokio::test]
async fn a_uri_bound_member_is_not_the_gateways_refusal() {
    let connect = Connect::new();

    // `InstanceId` is the one `@httpLabel` of both v1 metric endpoints
    // (`smithy_query(query="operation",operation="GetCurrentMetricData,GetMetricData")` -> target
    // `InstanceId`, length 1..100, httpLabel), so a label past that bound breaks a rule the model
    // states on a member the URI carries.
    let over_long = "k".repeat(101);
    let rows = [
        (
            "the real-time endpoint",
            current_metric_data(
                &connect,
                &over_long,
                json!({ "Filters": one_queue(), "CurrentMetrics": current_metric() }),
            )
            .await,
        ),
        (
            "the historical endpoint",
            metric_data(
                &connect,
                &over_long,
                json!({
                    "StartTime": WINDOW_START,
                    "EndTime": WINDOW_END,
                    "Filters": one_queue(),
                    "HistoricalMetrics": historical_metric(),
                }),
            )
            .await,
        ),
    ];

    for (case, answer) in rows {
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} {}",
            answer.status, answer.body
        );
        assert!(
            answer.error_code.starts_with(UNMODELLED_SHAPE),
            "case {case:?}: expected the validation envelope's shape, got {:?} {}",
            answer.error_code,
            answer.body
        );
        let sentence = wire_message(&answer.body).unwrap_or_default();
        assert!(
            sentence.contains("instanceId") && sentence.contains("less than or equal to 100"),
            "case {case:?}: the envelope names the member path and the rule, got {sentence:?}"
        );
        assert_ne!(
            sentence, INVALID_REQUEST_BODY_MESSAGE,
            "case {case:?}: a URI-bound member is not the body the gateway reads"
        );
    }
}

/// RULE: the number of dimensions a metric request may aggregate by is a limit this service
/// states in its own sentence — `You can specify a maximum of <n> groupings.` under the modelled
/// `Message` member of `InvalidParameterException` — applied the same way by the real-time and
/// the historical endpoint; a list inside the limit is not refused by it at all, and a grouping
/// the model's set does not carry is the body this service could not read.
#[tokio::test]
async fn the_grouping_limit_is_the_services_own_sentence_on_both_endpoints() {
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("groupings")).await;
    let expected = format!("You can specify a maximum of {GROUPINGS_MAXIMUM} groupings.");
    let values = grouping_values();

    // Every list length from none up to two past the limit, on both endpoints, built out of
    // distinct values of the model's own set.
    for count in 0..=GROUPINGS_MAXIMUM + 2 {
        let groupings: Vec<&str> = values.iter().take(count).copied().collect();
        assert_eq!(
            groupings.len(),
            count,
            "the model's set has enough values for a list of {count}"
        );
        let current = current_metric_data(
            &connect,
            &instance_id,
            json!({
                "Filters": one_queue(),
                "CurrentMetrics": current_metric(),
                "Groupings": groupings,
            }),
        )
        .await;
        let historical = metric_data(
            &connect,
            &instance_id,
            json!({
                "StartTime": WINDOW_START,
                "EndTime": WINDOW_END,
                "Filters": one_queue(),
                "HistoricalMetrics": historical_metric(),
                "Groupings": groupings,
            }),
        )
        .await;
        for (endpoint, answer) in [("real-time", current), ("historical", historical)] {
            let case = format!("{endpoint} with {count} groupings");
            if count <= GROUPINGS_MAXIMUM {
                assert_ne!(
                    modelled_message(&answer.body),
                    Some(expected.as_str()),
                    "case {case:?}: a list inside the limit is not refused by it, got {} {}",
                    answer.status,
                    answer.body
                );
                continue;
            }
            assert_eq!(
                answer.status, 400,
                "case {case:?}: expected HTTP 400, got {} {}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error_code, INVALID_PARAMETER_SHAPE,
                "case {case:?}: expected {INVALID_PARAMETER_SHAPE}, got {:?} {}",
                answer.error_code, answer.body
            );
            assert_eq!(
                modelled_message(&answer.body),
                Some(expected.as_str()),
                "case {case:?}: expected {expected:?} under the modelled member, got {}",
                answer.body
            );
            let rendered = answer.body.to_string();
            assert!(
                !rendered.contains("groupings") || !rendered.contains("satisfy constraint"),
                "case {case:?}: the limit's sentence names no member path, got {rendered}"
            );
        }
    }

    // A grouping the model's set does not carry is not a value this service can count towards
    // the limit at all: the whole body is what it could not read.
    for (case, grouping) in [
        ("a value of no set", "BY_SOMETHING"),
        ("an accepted value in lower case", "queue"),
        ("an accepted value misspelled", "ROUTING-PROFILE"),
    ] {
        let answer = metric_data(
            &connect,
            &instance_id,
            json!({
                "StartTime": WINDOW_START,
                "EndTime": WINDOW_END,
                "Filters": one_queue(),
                "HistoricalMetrics": historical_metric(),
                "Groupings": [grouping],
            }),
        )
        .await;
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (400, INVALID_REQUEST_SHAPE),
            "case {case:?}: expected HTTP 400 {INVALID_REQUEST_SHAPE}, got {} {}",
            answer.status,
            answer.body
        );
        assert_eq!(
            modelled_message(&answer.body),
            Some(INVALID_REQUEST_BODY_MESSAGE),
            "case {case:?}: expected the body-rejection sentence, got {}",
            answer.body
        );
        assert!(
            !answer.body.to_string().contains(grouping),
            "case {case:?}: the refusal must not reflect {grouping:?} back, got {}",
            answer.body
        );
    }
}

/// RULE: a filter list that names one key twice is refused by NAMING that key — `Invalid request
/// with duplicate filter: <filterKey>` under the modelled `Message` member — and that rule is
/// applied ahead of the list's own modelled bound, so a list that is both too long and repeats a
/// key is told about the repetition.
#[tokio::test]
async fn a_repeated_filter_key_is_named_ahead_of_the_list_bound() {
    let connect = Connect::new();

    // (case, the filter keys in the order the request lists them, the key the refusal names).
    // The rows differ in which entry repeats, how many entries there are, and whether the list
    // is also past its bound.
    let rows: Vec<(&str, Vec<&str>, &str)> = vec![
        ("the only two entries", vec!["QUEUE", "QUEUE"], "QUEUE"),
        (
            "the last two of three",
            vec!["QUEUE", "CHANNEL", "CHANNEL"],
            "CHANNEL",
        ),
        (
            "the first and the last of four",
            vec!["AGENT", "CHANNEL", "ROUTING_PROFILE", "AGENT"],
            "AGENT",
        ),
        (
            "a repetition in a list past its bound",
            vec![
                "QUEUE",
                "CHANNEL",
                "AGENT",
                "ROUTING_PROFILE",
                "QUEUE",
                "AGENT_HIERARCHY_LEVEL_ONE",
            ],
            "QUEUE",
        ),
        (
            "three of the same key",
            vec!["AGENT_HIERARCHY_LEVEL_TWO"; 3],
            "AGENT_HIERARCHY_LEVEL_TWO",
        ),
    ];

    for (case, keys, repeated) in rows {
        let answer = metric_data_v2(&connect, metric_data_v2_body(&keys)).await;
        let expected = format!("Invalid request with duplicate filter: {repeated}");
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code, INVALID_REQUEST_SHAPE,
            "case {case:?}: expected {INVALID_REQUEST_SHAPE}, got {:?} {}",
            answer.error_code, answer.body
        );
        assert_eq!(
            modelled_message(&answer.body),
            Some(expected.as_str()),
            "case {case:?}: expected {expected:?} under the modelled member, got {}",
            answer.body
        );
    }

    // Distinct keys inside the bound break neither rule, so neither sentence is answered.
    for (case, keys) in [
        ("one key", vec!["QUEUE"]),
        (
            "the most the bound admits",
            vec![
                "QUEUE",
                "CHANNEL",
                "AGENT",
                "ROUTING_PROFILE",
                "AGENT_HIERARCHY_LEVEL_ONE",
            ],
        ),
    ] {
        let answer = metric_data_v2(&connect, metric_data_v2_body(&keys)).await;
        let rendered = answer.body.to_string();
        assert!(
            !rendered.contains("duplicate filter") && !rendered.contains(INVALID_FILTER_LIST_MESSAGE),
            "case {case:?}: distinct keys inside the bound are refused by neither rule, got {} {rendered}",
            answer.status
        );
    }

    // Distinct keys PAST the bound are refused by the list's own modelled bound, named as the
    // list it is — stated once the de-duplication rule has nothing to say.
    let keys = [
        "QUEUE",
        "CHANNEL",
        "AGENT",
        "ROUTING_PROFILE",
        "AGENT_HIERARCHY_LEVEL_ONE",
        "AGENT_HIERARCHY_LEVEL_TWO",
    ];
    let answer = metric_data_v2(&connect, metric_data_v2_body(&keys)).await;
    assert_eq!(
        (answer.status, answer.error_code.as_str()),
        (400, INVALID_REQUEST_SHAPE),
        "case distinct keys past the bound: expected HTTP 400 {INVALID_REQUEST_SHAPE}, got {} {}",
        answer.status,
        answer.body
    );
    assert_eq!(
        modelled_message(&answer.body),
        Some(INVALID_FILTER_LIST_MESSAGE),
        "case distinct keys past the bound: expected the filter-list sentence, got {}",
        answer.body
    );
}

/// RULE: the v2 metric endpoint's own grouping limit is its own published sentence — `You
/// exceeded the maximum of groupings allowed.` under the modelled `Message` member of
/// `InvalidParameterException` — at its own larger bound: every list up to that bound passes it,
/// and that sentence is not the one the v1 endpoints state for their smaller limit.
#[tokio::test]
async fn the_v2_grouping_limit_is_its_own_sentence_at_its_own_bound() {
    let connect = Connect::new();

    for count in 0..=GROUPINGS_V2_MAXIMUM + 2 {
        let groupings: Vec<String> = (0..count).map(|slot| format!("GROUPING_{slot}")).collect();
        let mut body = metric_data_v2_body(&["QUEUE"]);
        body["Groupings"] = json!(groupings);
        let answer = metric_data_v2(&connect, body).await;
        let case = format!("the v2 endpoint with {count} groupings");
        if count <= GROUPINGS_V2_MAXIMUM {
            assert_ne!(
                modelled_message(&answer.body),
                Some(TOO_MANY_GROUPINGS_V2_MESSAGE),
                "case {case:?}: a list inside the limit is not refused by it, got {} {}",
                answer.status,
                answer.body
            );
            continue;
        }
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (400, INVALID_PARAMETER_SHAPE),
            "case {case:?}: expected HTTP 400 {INVALID_PARAMETER_SHAPE}, got {} {}",
            answer.status,
            answer.body
        );
        assert_eq!(
            modelled_message(&answer.body),
            Some(TOO_MANY_GROUPINGS_V2_MESSAGE),
            "case {case:?}: expected the v2 limit's sentence, got {}",
            answer.body
        );
    }

    // The two limits are different limits, worded differently: the v2 endpoint admits more
    // groupings than the v1 endpoints, and says so in its own words.
    const _: () = assert!(GROUPINGS_V2_MAXIMUM > GROUPINGS_MAXIMUM);
    assert_ne!(
        TOO_MANY_GROUPINGS_V2_MESSAGE,
        format!("You can specify a maximum of {GROUPINGS_MAXIMUM} groupings."),
        "the two endpoints state different sentences for their own limits"
    );
}
