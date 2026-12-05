// SPDX-License-Identifier: CC0-1.0

//! What `GetMetricData` refuses before it reads any state, and the words Amazon Connect
//! refuses it in — driven over HTTP through the same `MultiServiceRouter` the emulator serves
//! with.
//!
//! RULE under test, in four halves:
//!
//! * THE PRE-READ CHAIN. Every rule this operation holds its own members to is applied BEFORE
//!   the instance is resolved, so a malformed request addressed to an instance this account
//!   does not hold is answered 400 about the member it got wrong rather than 404 about the
//!   instance.
//! * THE QUEUE. A filter that names no queue is one this endpoint cannot narrow by, so a
//!   request carrying one is refused whatever else that filter names — and a filter naming the
//!   queue, by id or by ARN, is served.
//! * THE METRICS. Each metric is reported in the one unit and statistic its own published
//!   catalog entry states, so a request asking for another is refused by naming the metric and
//!   what it should have asked for; the one metric whose entry publishes a threshold rule
//!   cannot be retrieved without a threshold; and a metric list that arrived empty is the
//!   member it left unfilled.
//! * THE OWNERSHIP. An `InstanceId` this account does not hold — one it was never given and
//!   one a delete retired alike — is refused 404 by naming the account the call was signed for
//!   and the identifier the request addressed.
//!
//! Each suite is driven over a TABLE spanning what its rule generalises over (what else the
//! filter names and which form the queue takes, the metric and the unit and statistic it
//! publishes, the form of the identifier and how this account came not to hold it) rather than
//! over one recorded call.

use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::state::{
    HISTORICAL_METRICS_PARAMETER, INVALID_REQUEST_BODY_MESSAGE, QUEUE_REQUIRED_MESSAGE,
    SERVICE_LEVEL_METRIC, SERVICE_LEVEL_THRESHOLD_MESSAGE,
};

use super::harness::{connect_managed, Answer, Connect, ABSENT_ID};
/// The modelled 400s this operation answers, and the 404 it answers for an instance this
/// account does not hold.
const INVALID_PARAMETER_SHAPE: &str = "InvalidParameterException";
/// See [`INVALID_PARAMETER_SHAPE`].
const INVALID_REQUEST_SHAPE: &str = "InvalidRequestException";
/// See [`INVALID_PARAMETER_SHAPE`].
const NOT_FOUND_SHAPE: &str = "ResourceNotFoundException";

/// The units `com.amazonaws.connect#Unit` declares
/// (`smithy_query(query="shape",shape="Unit")`), so a row can ask for a unit that is not the
/// one its metric publishes.
const UNITS: [&str; 3] = ["SECONDS", "COUNT", "PERCENT"];
/// The statistics `com.amazonaws.connect#Statistic` declares
/// (`smithy_query(query="shape",shape="Statistic")`).
const STATISTICS: [&str; 3] = ["SUM", "MAX", "AVG"];

/// Metrics of the catalog `GetMetricData` publishes, each with the unit and statistic its own
/// entry states (`smithy_query(query="doc",shape="GetMetricDataRequest",member="HistoricalMetrics")`;
/// `HOLD_TIME` is the name the model's enum carries for that catalog's `AVG_HOLD_TIME` entry).
/// The rows span all three units and all three statistics, and none of them is the metric the
/// recorded refusal was about.
const CATALOG: [(&str, &str, &str); 6] = [
    ("CONTACTS_QUEUED", "COUNT", "SUM"),
    ("CONTACTS_TRANSFERRED_OUT_FROM_QUEUE", "COUNT", "SUM"),
    ("QUEUED_TIME", "SECONDS", "MAX"),
    ("QUEUE_ANSWER_TIME", "SECONDS", "AVG"),
    ("HOLD_TIME", "SECONDS", "AVG"),
    ("OCCUPANCY", "PERCENT", "AVG"),
];

impl Connect {
    /// `GetMetricData`: `POST /metrics/historical/{InstanceId}`.
    async fn report(&self, instance_id: &str, body: Value) -> Answer {
        self.send_answer(
            "POST",
            &format!("/metrics/historical/{instance_id}"),
            Some(body),
        )
        .await
    }

    /// `DeleteInstance`: `DELETE /instance/{InstanceId}`, asserting it was deleted. (The
    /// lifecycle suite's own helper hands back the status instead, so this one is named for
    /// what it asserts.)
    async fn retire_instance(&self, instance_id: &str) {
        let answer = self
            .send_answer("DELETE", &format!("/instance/{instance_id}"), None)
            .await;
        assert_eq!(
            answer.status, 200,
            "DeleteInstance {instance_id}: got {} {}",
            answer.status, answer.body
        );
    }
}

/// The instant a window is anchored to: the newest five-minute boundary that is not in the
/// future, so no case depends on when it runs.
fn anchor() -> u64 {
    let interval = 5 * 60;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .expect("an instant after the epoch")
        .as_secs();
    now / interval * interval
}

/// A `GetMetricData` body over a window every rule admits, with `filters` and `metrics`.
fn body(filters: Value, metrics: Value) -> Value {
    let anchor = anchor();
    json!({
        "StartTime": anchor - 5 * 60,
        "EndTime": anchor,
        "Filters": filters,
        "HistoricalMetrics": metrics,
    })
}

/// One `HistoricalMetrics` entry.
fn metric(name: &str, unit: &str, statistic: &str) -> Value {
    json!({ "Name": name, "Unit": unit, "Statistic": statistic })
}

/// The `Message` member the model declares for this operation's refusals.
fn message(answer: &Answer) -> Option<&str> {
    answer.body["Message"].as_str()
}

/// RULE: a filter this endpoint cannot narrow by — one naming no queue — is refused 400
/// whatever else it names and whichever instance the request addressed, and a filter naming the
/// queue in either of the two forms it may be named in is served.
#[tokio::test]
async fn a_filter_that_names_no_queue_is_refused_before_the_instance_is_read() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("metric-queue-filter"))
        .await;
    let (queue_id, queue_arn) = connect.born_queue(&instance_id).await;
    let metrics = json!([metric("CONTACTS_QUEUED", "COUNT", "SUM")]);

    // (case, the filter). The rows span what else a filter can name while naming no queue.
    let refused: Vec<(&str, Value)> = vec![
        ("a filter naming nothing at all", json!({})),
        (
            "a filter naming only a channel",
            json!({ "Channels": ["CHAT"] }),
        ),
        (
            "a filter naming only a subtype",
            json!({ "Subtypes": ["connect:Guide"] }),
        ),
        (
            "a filter naming routing profiles but no queue",
            json!({ "RoutingProfiles": [ABSENT_ID] }),
        ),
        (
            "a filter naming every other list it may carry",
            json!({
                "Channels": ["CHAT", "VOICE"],
                "Subtypes": ["connect:Guide"],
                "AgentStatuses": [ABSENT_ID],
            }),
        ),
    ];

    for (case, filters) in refused {
        // The instance this account holds and one it does not: the rule is the request's, so
        // both are answered about the filter rather than about the instance.
        for (addressed, instance) in [
            ("the instance it holds", instance_id.as_str()),
            ("an instance it does not hold", ABSENT_ID),
        ] {
            let answer = connect
                .report(instance, body(filters.clone(), metrics.clone()))
                .await;
            assert_eq!(
                (answer.status, answer.error_code.as_str()),
                (400, INVALID_PARAMETER_SHAPE),
                "case {case:?} against {addressed:?}: expected HTTP 400 \
                 {INVALID_PARAMETER_SHAPE}, got {} {}",
                answer.status,
                answer.body
            );
            assert_eq!(
                message(&answer),
                Some(QUEUE_REQUIRED_MESSAGE),
                "case {case:?} against {addressed:?}: expected {QUEUE_REQUIRED_MESSAGE:?}, got {}",
                answer.body
            );
        }
    }

    // A queue list the model's own `@length` minimum rules out never reaches the handler: it is
    // the body the plane in front of it could not read, which carries its sentence under that
    // plane's own lowercase wire key rather than the modelled member.
    let empty = connect
        .report(&instance_id, body(json!({ "Queues": [] }), metrics.clone()))
        .await;
    assert_eq!(
        (empty.status, empty.body["message"].as_str()),
        (400, Some(INVALID_REQUEST_BODY_MESSAGE)),
        "case an empty queue list: expected the body-rejection sentence, got {} {}",
        empty.status,
        empty.body
    );

    // (case, the filter): naming the queue is what the rule asks for, in either form.
    let served: Vec<(&str, Value)> = vec![
        (
            "the queue by its id",
            json!({ "Queues": [queue_id.clone()] }),
        ),
        (
            "the queue by its ARN",
            json!({ "Queues": [queue_arn.clone()] }),
        ),
        (
            "the queue beside a channel",
            json!({ "Queues": [queue_id.clone()], "Channels": ["CHAT"] }),
        ),
        (
            "the queue twice over, by both of its forms",
            json!({ "Queues": [queue_id, queue_arn] }),
        ),
    ];
    for (case, filters) in served {
        let answer = connect
            .report(&instance_id, body(filters, metrics.clone()))
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the report served, got {} {}",
            answer.status, answer.body
        );
    }
}

/// RULE: a metric is reported in the one unit and statistic its own published entry states, so
/// a request asking for another is refused by naming the metric and what that metric publishes
/// — while every metric asked for as published is served.
#[tokio::test]
async fn a_metric_is_asked_for_in_the_unit_and_statistic_it_publishes() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("metric-catalog"))
        .await;
    let (queue_id, _) = connect.born_queue(&instance_id).await;
    let filters = json!({ "Queues": [queue_id] });

    for (name, unit, statistic) in CATALOG {
        // As published: served, and the metric comes back as the request named it.
        let served = connect
            .report(
                &instance_id,
                body(filters.clone(), json!([metric(name, unit, statistic)])),
            )
            .await;
        assert_eq!(
            served.status, 200,
            "case {name} as published: expected the metric served, got {} {}",
            served.status, served.body
        );

        let other_unit = UNITS
            .iter()
            .find(|candidate| **candidate != unit)
            .expect("the unit set holds another unit");
        let other_statistic = STATISTICS
            .iter()
            .find(|candidate| **candidate != statistic)
            .expect("the statistic set holds another statistic");
        let expected_unit = format!(
            "The Unit specified for the metric does not match. The Unit for the metric {name} \
             should be {unit}."
        );
        let expected_statistic = format!(
            "The Statistic specified for the metric does not match. The Statistic for the \
             metric {name} should be {statistic}."
        );

        // (case, the entry asked for, the sentence it is refused in). The unit is judged ahead
        // of the statistic, so an entry breaking both is told about the unit.
        let rows: Vec<(String, Value, &str)> = vec![
            (
                format!("{name} in {other_unit} rather than {unit}"),
                metric(name, other_unit, statistic),
                expected_unit.as_str(),
            ),
            (
                format!("{name} with the statistic {other_statistic} rather than {statistic}"),
                metric(name, unit, other_statistic),
                expected_statistic.as_str(),
            ),
            (
                format!("{name} with neither its unit nor its statistic"),
                metric(name, other_unit, other_statistic),
                expected_unit.as_str(),
            ),
        ];
        for (case, entry, expected) in rows {
            // Addressed to an instance this account does not hold: the entry is judged first.
            let answer = connect
                .report(ABSENT_ID, body(filters.clone(), json!([entry])))
                .await;
            assert_eq!(
                (answer.status, answer.error_code.as_str()),
                (400, INVALID_PARAMETER_SHAPE),
                "case {case:?}: expected HTTP 400 {INVALID_PARAMETER_SHAPE}, got {} {}",
                answer.status,
                answer.body
            );
            assert_eq!(
                message(&answer),
                Some(expected),
                "case {case:?}: expected {expected:?}, got {}",
                answer.body
            );
        }

        // The entry that broke a rule is the one the refusal names, whichever entry of the
        // list it is: a good entry beside it changes nothing.
        let after = connect
            .report(
                &instance_id,
                body(
                    filters.clone(),
                    json!([
                        metric("CONTACTS_QUEUED", "COUNT", "SUM"),
                        metric(name, other_unit, statistic),
                    ]),
                ),
            )
            .await;
        assert_eq!(
            message(&after),
            Some(expected_unit.as_str()),
            "case {name} as the second entry of the list: expected {expected_unit:?}, got {}",
            after.body
        );
    }
}

/// RULE: the one metric whose catalog entry publishes a threshold rule cannot be retrieved
/// without a threshold, and a metric list that arrived empty is the member the request left
/// unfilled.
#[tokio::test]
async fn the_metric_list_states_what_its_entries_still_need() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("metric-thresholds"))
        .await;
    let (queue_id, _) = connect.born_queue(&instance_id).await;
    let filters = json!({ "Queues": [queue_id] });
    let service_level = |threshold: Option<Value>| -> Value {
        let mut entry = metric(SERVICE_LEVEL_METRIC, "PERCENT", "AVG");
        if let Some(threshold) = threshold {
            entry["Threshold"] = threshold;
        }
        entry
    };

    // No threshold, alone and beside another entry: the metric that needs one is named.
    for (case, metrics) in [
        ("alone", json!([service_level(None)])),
        (
            "beside a metric that needs none",
            json!([
                metric("CONTACTS_QUEUED", "COUNT", "SUM"),
                service_level(None),
            ]),
        ),
    ] {
        let answer = connect
            .report(ABSENT_ID, body(filters.clone(), metrics))
            .await;
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (400, INVALID_PARAMETER_SHAPE),
            "case the threshold-less metric {case}: expected HTTP 400 \
             {INVALID_PARAMETER_SHAPE}, got {} {}",
            answer.status,
            answer.body
        );
        assert_eq!(
            message(&answer),
            Some(SERVICE_LEVEL_THRESHOLD_MESSAGE),
            "case the threshold-less metric {case}: expected \
             {SERVICE_LEVEL_THRESHOLD_MESSAGE:?}, got {}",
            answer.body
        );
    }

    // With the threshold its entry publishes ("For Comparison, you must enter LT"), it is
    // served, and the metric is reported back as the request named it.
    let threshold = json!({ "Comparison": "LT", "ThresholdValue": 30 });
    let served = connect
        .report(
            &instance_id,
            body(filters.clone(), json!([service_level(Some(threshold))])),
        )
        .await;
    assert_eq!(
        served.status, 200,
        "case the metric with its threshold: expected the report served, got {} {}",
        served.status, served.body
    );

    // A list that arrived empty names no metric to report at all.
    let empty = connect.report(ABSENT_ID, body(filters, json!([]))).await;
    let expected = format!("Missing required parameter {HISTORICAL_METRICS_PARAMETER}");
    assert_eq!(
        (empty.status, empty.error_code.as_str()),
        (400, INVALID_REQUEST_SHAPE),
        "case an empty metric list: expected HTTP 400 {INVALID_REQUEST_SHAPE}, got {} {}",
        empty.status,
        empty.body
    );
    assert_eq!(
        message(&empty),
        Some(expected.as_str()),
        "case an empty metric list: expected {expected:?}, got {}",
        empty.body
    );
}

/// RULE: an `InstanceId` this account does not hold is refused 404 by naming the account the
/// call was signed for and the identifier the request addressed — one the account was never
/// given and one a delete retired alike.
#[tokio::test]
async fn an_instance_this_account_does_not_hold_is_refused_by_naming_both() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("metric-ownership"))
        .await;
    let (queue_id, _) = connect.born_queue(&instance_id).await;
    let filters = json!({ "Queues": [queue_id] });
    let metrics = json!([metric("CONTACTS_QUEUED", "COUNT", "SUM")]);

    // The instance this account really holds is reported on rather than refused.
    let held = connect
        .report(&instance_id, body(filters.clone(), metrics.clone()))
        .await;
    assert_eq!(
        held.status, 200,
        "case the instance this account holds: expected the report served, got {} {}",
        held.status, held.body
    );

    // The identifier of an instance this account held until a delete retired it is one it does
    // not hold any more, so it takes the same sentence.
    connect.retire_instance(&instance_id).await;

    // (case, the identifier addressed). The rows span how an account comes not to hold an
    // identifier and the forms such a label can take inside the member's modelled bound.
    let rows: Vec<(&str, String)> = vec![
        ("an identifier it was never given", ABSENT_ID.to_string()),
        (
            "another identifier of the minted form",
            "7f3c9b21-0d4e-4a86-9c15-2b6f8e5d1a30".to_string(),
        ),
        (
            "a label of no minted form at all",
            "not-an-instance".to_string(),
        ),
        (
            "the longest label the member admits",
            "i".repeat(100),
        ),
        ("the identifier a delete retired", instance_id.clone()),
    ];

    for (case, addressed) in rows {
        let answer = connect
            .report(&addressed, body(filters.clone(), metrics.clone()))
            .await;
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (404, NOT_FOUND_SHAPE),
            "case {case:?}: expected HTTP 404 {NOT_FOUND_SHAPE}, got {} {}",
            answer.status,
            answer.body
        );
        let expected = format!(
            "AWS account: {} doesn't own instance {addressed}",
            engine::emulator_account_id()
        );
        assert_eq!(
            message(&answer),
            Some(expected.as_str()),
            "case {case:?}: expected {expected:?}, got {}",
            answer.body
        );
    }
}
