// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of `GetMetricData`, driven over HTTP through the same
//! `MultiServiceRouter` the emulator serves with.
//!
//! RULE under test, in four halves:
//!
//! * THE WINDOW. Both bounds fall on a five-minute interval, the end is after the start, the
//!   range between them is under 24 hours and the start is no earlier than 24 hours before the
//!   call — each of those a sentence the operation's own input members publish, and each
//!   refusal naming the member whose rule the request broke.
//! * THE DIMENSIONS. One result per combination of the dimension values the request's groupings
//!   name — drawn from the resources the INSTANCE holds and narrowed by the request's filter —
//!   and only for a combination the window holds a contact for, because a result stands for
//!   metric DATA: a request about resources that saw no contact is answered with an empty
//!   result list, never with a row of zeroes per resource. With no grouping there is the one
//!   summary result, carrying no dimensions.
//! * THE VALUES. Each requested metric is reported back exactly as the request named it, with
//!   the value counted off the contacts of that row: the contacts that arrived inside the
//!   window, the ones disconnected inside it before any agent answered, and how long those
//!   waited. A metric measuring what an agent did with a contact has no record to count and is
//!   zero.
//! * THE PAGE. `MaxResults` cuts the report into pages with a `NextToken` handed back exactly
//!   while rows remain, and a token that names no position in THIS report — one this service
//!   never issued, or one issued for a request carrying other parameters — is refused rather
//!   than read as a restart from the beginning.
//!
//! Each suite is driven over a TABLE spanning what its rule generalises over (the bound and the
//! way it is broken, the grouping and the dimension it names, the metric and what it measures,
//! the page size and the form of the token), rather than over one recorded call.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::ops::types::SegmentAttributeValue;
use service_com_amazonaws_connect_amazonconnectservice::state::{
    self as connect_state, ChatContactRecord, CHAT_CHANNEL, CONTACT_SUBTYPE_SEGMENT_ATTRIBUTE,
    HISTORICAL_METRICS_PARAMETER, HISTORICAL_METRICS_PER_REQUEST_MAXIMUM,
    METRIC_TIME_INTERVAL_MESSAGE, METRIC_TIME_RANGE_MESSAGE, METRIC_WINDOW_INTERVAL,
    METRIC_WINDOW_MAXIMUM, NEXT_TOKEN_NOT_ISSUED_MESSAGE, START_TIME_WITHIN_24_HOURS_MESSAGE,
    TIME_RANGE_EXCEEDS_MESSAGE,
};

use super::harness::{connect_managed, Answer, Connect, ABSENT_ID, FLOW_CONTENT};

/// The modelled 400s this operation answers, and the 404 it answers for an instance it could
/// not resolve.
const INVALID_PARAMETER_SHAPE: &str = "InvalidParameterException";
/// See [`INVALID_PARAMETER_SHAPE`].
const INVALID_REQUEST_SHAPE: &str = "InvalidRequestException";
/// See [`INVALID_PARAMETER_SHAPE`].
const NOT_FOUND_SHAPE: &str = "ResourceNotFoundException";

/// One chat contact the store is seeded with: the second it arrived, the second its own window
/// closes, and the channel subtype it carries, if any.
type SeededContact = (u64, u64, Option<&'static str>);

/// One row of the dimension table: how the request groups and filters, and the report that must
/// answer it — the `Dimensions` member of each result it holds, in the order it holds them,
/// each paired with that result's `CONTACTS_QUEUED`.
struct DimensionCase {
    case: &'static str,
    filters: Value,
    groupings: Value,
    expected: Vec<(Value, f64)>,
}

/// One row of the value table: the contacts the instance holds, and what each metric of the
/// report must then carry.
struct ValueCase {
    case: &'static str,
    contacts: Vec<SeededContact>,
    expected: Vec<(&'static str, f64)>,
}

/// Whole seconds since the epoch.
fn epoch_seconds(at: SystemTime) -> u64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .expect("an instant after the epoch")
        .as_secs()
}

/// The newest instant on the five-minute interval that is not in the future: the anchor every
/// window and every seeded contact below is placed relative to, so no case depends on when it
/// runs.
fn anchor() -> u64 {
    let interval = METRIC_WINDOW_INTERVAL.as_secs();
    epoch_seconds(SystemTime::now()) / interval * interval
}

/// The instant `seconds` since the epoch names.
fn instant(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

/// A `HistoricalMetrics` entry, with the unit and statistic the model publishes for that metric
/// (`smithy_query(query="doc",shape="GetMetricDataRequest",member="HistoricalMetrics")`).
fn metric(name: &str, statistic: &str, unit: &str) -> Value {
    json!({ "Name": name, "Statistic": statistic, "Unit": unit })
}

/// The metrics every row below is asked for: two counts, one duration and one the emulator
/// holds no record for.
fn metrics() -> Value {
    json!([
        metric("CONTACTS_QUEUED", "SUM", "COUNT"),
        metric("CONTACTS_ABANDONED", "SUM", "COUNT"),
        metric("ABANDON_TIME", "AVG", "SECONDS"),
        metric("CONTACTS_HANDLED", "SUM", "COUNT"),
    ])
}

impl Connect {
    /// `GetMetricData`: `POST /metrics/historical/{InstanceId}`.
    async fn metric_data(&self, instance_id: &str, body: Value) -> Answer {
        self.send_answer(
            "POST",
            &format!("/metrics/historical/{instance_id}"),
            Some(body),
        )
        .await
    }

    /// A `GetMetricData` body over the window `[start, end)` with `filters` and `groupings`.
    fn metric_body(start: u64, end: u64, filters: Value, groupings: Value) -> Value {
        json!({
            "StartTime": start,
            "EndTime": end,
            "Filters": filters,
            "Groupings": groupings,
            "HistoricalMetrics": metrics(),
        })
    }

    /// `StartChatContact` through the flow `flow_id`, asserting success and handing back the
    /// contact id it minted.
    async fn start_chat(&self, instance_id: &str, flow_id: &str, display_name: &str) -> String {
        let answer = self
            .send_answer(
                "PUT",
                "/contact/chat",
                Some(json!({
                    "InstanceId": instance_id,
                    "ContactFlowId": flow_id,
                    "ParticipantDetails": { "DisplayName": display_name },
                })),
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "StartChatContact {display_name}: got {} {}",
            answer.status, answer.body
        );
        answer.body["ContactId"]
            .as_str()
            .unwrap_or_else(|| panic!("StartChatContact answers a ContactId, got {}", answer.body))
            .to_string()
    }

    /// A flow of `instance_id` a chat can be started through, by its identifier.
    async fn flow_id(&self, instance_id: &str, name: &str) -> String {
        let arn = self
            .contact_flow_arn(
                instance_id,
                json!({ "Name": name, "Type": "CONTACT_FLOW", "Content": FLOW_CONTENT }),
            )
            .await;
        arn.rsplit('/')
            .next()
            .expect("a flow ARN ends in the flow id")
            .to_string()
    }

    /// The identifier alone of the queue the instance was born with
    /// (`super::harness::Connect::born_queue`).
    async fn a_queue_id(&self, instance_id: &str) -> String {
        self.born_queue(instance_id).await.0
    }

    /// Put `contacts` in `instance_id`'s store, replacing whatever it held.
    ///
    /// Seeded the way the chat suite beside this one seeds the store: the contacts a metric is
    /// counted off are what `StartChatContact` records, and placing them at instants of this
    /// suite's own choosing is what lets a window case assert on contacts the clock has already
    /// moved past without waiting for it.
    fn seed_contacts(&self, instance_id: &str, contacts: &[SeededContact]) {
        let store = connect_state::service_state(self.engine()).expect("the Amazon Connect store");
        let mut state = store.lock();
        let instance = state
            .instances
            .get_mut(instance_id)
            .expect("the created instance");
        instance.chat_contacts.clear();
        for (serial, (started, ends, subtype)) in contacts.iter().enumerate() {
            let id = format!("seeded-contact-{serial}");
            instance
                .chat_contacts
                .insert(id.clone(), seeded_chat(&id, *started, *ends, *subtype));
        }
    }
}

/// One chat contact record: started at `started`, its own window closing at `ends`, carrying
/// `subtype` as its `connect:Subtype` segment attribute when it has one.
fn seeded_chat(id: &str, started: u64, ends: u64, subtype: Option<&str>) -> ChatContactRecord {
    let mut segment_attributes = BTreeMap::new();
    if let Some(subtype) = subtype {
        segment_attributes.insert(
            CONTACT_SUBTYPE_SEGMENT_ATTRIBUTE.to_string(),
            SegmentAttributeValue {
                value_string: Some(subtype.to_string()),
                ..SegmentAttributeValue::default()
            },
        );
    }
    ChatContactRecord {
        id: id.to_string(),
        initial_contact_id: id.to_string(),
        continued_from_contact_id: None,
        related_contact_id: None,
        participant_id: format!("{id}-participant"),
        participant_token: format!("{id}-token"),
        display_name: "Seeded Customer".to_string(),
        attributes: BTreeMap::new(),
        segment_attributes,
        customer_id: None,
        disconnect_on_customer_exit: Vec::new(),
        participant_response_mode: None,
        supported_messaging_content_types: vec!["text/plain".to_string()],
        streaming: None,
        client_token: None,
        started_at: instant(started),
        ends_at: instant(ends),
        last_updated_at: instant(started),
        stopped: None,
        media_processing_stopped: false,
        media_processing: None,
    }
}

/// The value of `name` in the first result of `answer`, or `None` when the report holds no
/// result at all.
fn value_of(answer: &Answer, name: &str) -> Option<f64> {
    value_of_row(&answer.body["MetricResults"][0], name)
}

/// The value of the metric `name` in one result row.
fn value_of_row(row: &Value, name: &str) -> Option<f64> {
    row["Collections"]
        .as_array()?
        .iter()
        .find(|collection| collection["Metric"]["Name"] == json!(name))
        .and_then(|collection| collection["Value"].as_f64())
}

/// The results of a report, in the order it reported them.
fn results(answer: &Answer) -> Vec<Value> {
    answer.body["MetricResults"]
        .as_array()
        .unwrap_or_else(|| panic!("MetricResults is always a list, got {}", answer.body))
        .clone()
}

/// RULE: the window's two bounds are held to the rules their own members publish, and a request
/// that breaks one is refused 400 `InvalidParameterException` in the sentence this endpoint
/// states for the rule it broke — while a window inside every one of them is served.
#[tokio::test]
async fn the_window_is_held_to_the_rules_its_own_members_publish() {
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("metric-window")).await;
    let queue_id = connect.a_queue_id(&instance_id).await;
    let anchor = anchor();
    let interval = METRIC_WINDOW_INTERVAL.as_secs();
    let day = METRIC_WINDOW_MAXIMUM.as_secs();
    let filters = json!({ "Queues": [queue_id], "Channels": [CHAT_CHANNEL] });

    // (case, start, end, the sentence the refusal states). The rows span both bounds and every
    // rule each publishes: the interval they fall on, their order, the length of the range and
    // how far back it reaches.
    let rows: Vec<(&str, u64, u64, &str)> = vec![
        (
            "a start one second off the interval",
            anchor - interval + 1,
            anchor,
            METRIC_TIME_INTERVAL_MESSAGE,
        ),
        (
            "an end one second off the interval",
            anchor - interval,
            anchor - 1,
            METRIC_TIME_INTERVAL_MESSAGE,
        ),
        (
            "an end at the start",
            anchor,
            anchor,
            METRIC_TIME_RANGE_MESSAGE,
        ),
        (
            "an end one interval before the start",
            anchor,
            anchor - interval,
            METRIC_TIME_RANGE_MESSAGE,
        ),
        (
            "a range one interval past 24 hours",
            anchor - interval,
            anchor + day,
            TIME_RANGE_EXCEEDS_MESSAGE,
        ),
        (
            "a start one interval past 24 hours ago",
            anchor - day - interval,
            anchor - day,
            START_TIME_WITHIN_24_HOURS_MESSAGE,
        ),
    ];

    for (case, start, end, expected) in rows {
        let answer = connect
            .metric_data(
                &instance_id,
                Connect::metric_body(start, end, filters.clone(), json!([])),
            )
            .await;
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (400, INVALID_PARAMETER_SHAPE),
            "case {case:?}: expected HTTP 400 {INVALID_PARAMETER_SHAPE}, got {} {}",
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.body["Message"].as_str(),
            Some(expected),
            "case {case:?}: expected {expected:?}, got {}",
            answer.body
        );
    }

    // (case, start, end): windows inside every rule, including each published bound — the
    // shortest range there is, the oldest start the rules admit, and a range of exactly the
    // 24 hours a caller asking for "the last day" sends.
    let served: Vec<(&str, u64, u64)> = vec![
        ("one interval ending now", anchor - interval, anchor),
        (
            "the oldest start admitted",
            anchor - day + interval,
            anchor - day + 2 * interval,
        ),
        (
            "a range of exactly 24 hours",
            anchor - day + interval,
            anchor + interval,
        ),
        ("a window ending in the future", anchor, anchor + interval),
    ];
    for (case, start, end) in served {
        let answer = connect
            .metric_data(
                &instance_id,
                Connect::metric_body(start, end, filters.clone(), json!([])),
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the window served, got {} {}",
            answer.status, answer.body
        );
    }

    // The metrics belong to an instance this account holds, so a request naming one it does
    // not reports no metrics at all — and says so by naming the account and that identifier.
    let missing = connect
        .metric_data(
            ABSENT_ID,
            Connect::metric_body(anchor - interval, anchor, filters, json!([])),
        )
        .await;
    assert_eq!(
        (missing.status, missing.error_code.as_str()),
        (404, NOT_FOUND_SHAPE),
        "case an instance the store does not hold: expected HTTP 404 {NOT_FOUND_SHAPE}, got {} {}",
        missing.status,
        missing.body
    );
    let expected = format!(
        "AWS account: {} doesn't own instance {ABSENT_ID}",
        engine::emulator_account_id()
    );
    assert_eq!(
        missing.body["Message"].as_str(),
        Some(expected.as_str()),
        "case an instance the store does not hold: expected {expected:?}, got {}",
        missing.body
    );
}

/// RULE: a result stands for metric DATA — one per dimension combination the window holds a
/// contact for, drawn from the instance's own resources — so a dimension nothing was recorded
/// under is absent from the report rather than reported as a row of zeroes.
#[tokio::test]
async fn a_result_is_reported_for_a_dimension_the_window_holds_contacts_for() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("metric-dimensions"))
        .await;
    let (queue_id, queue_arn) = connect.born_queue(&instance_id).await;
    let anchor = anchor();
    let interval = METRIC_WINDOW_INTERVAL.as_secs();
    let (start, end) = (anchor - 2 * interval, anchor);

    // Two contacts inside the window, one of them disconnected inside it after waiting a
    // minute, and one contact wholly before it. One carries a channel subtype.
    connect.seed_contacts(
        &instance_id,
        &[
            (anchor - 300, anchor - 240, Some("connect:Guide")),
            (anchor - 480, anchor + 3_600, None),
            (anchor - 4 * interval, anchor - 3 * interval, None),
        ],
    );

    // One row per way of grouping and filtering, with the report that must answer it. The rows
    // span the groupings this service holds a dimension for, the ones it holds none for, both
    // forms a queue may be named in, and filters that narrow the scope to nothing.
    let rows: Vec<DimensionCase> = vec![
        DimensionCase {
            case: "no grouping: the one summary of the whole scope",
            filters: json!({ "Queues": [queue_id.clone()], "Channels": [CHAT_CHANNEL] }),
            groupings: json!([]),
            expected: vec![(Value::Null, 2.0)],
        },
        DimensionCase {
            case: "the queue named by its ARN rather than its id",
            filters: json!({ "Queues": [queue_arn.clone()] }),
            groupings: json!([]),
            expected: vec![(Value::Null, 2.0)],
        },
        DimensionCase {
            case: "grouped by channel, filtered to two channels",
            filters: json!({ "Queues": [queue_id.clone()], "Channels": [CHAT_CHANNEL, "VOICE"] }),
            groupings: json!(["CHANNEL"]),
            expected: vec![(json!({ "Channel": CHAT_CHANNEL }), 2.0)],
        },
        DimensionCase {
            case: "grouped by channel with no channel filter",
            filters: json!({ "Queues": [queue_id.clone()], "Channels": [] }),
            groupings: json!(["CHANNEL"]),
            expected: vec![(json!({ "Channel": CHAT_CHANNEL }), 2.0)],
        },
        DimensionCase {
            case: "grouped by the subtype its contacts carry",
            filters: json!({ "Queues": [queue_id.clone()], "Channels": [CHAT_CHANNEL] }),
            groupings: json!(["SUBTYPE"]),
            expected: vec![(json!({ "Subtype": "connect:Guide" }), 1.0)],
        },
        DimensionCase {
            case: "grouped by channel and subtype together",
            filters: json!({ "Queues": [queue_id.clone()], "Channels": [CHAT_CHANNEL] }),
            groupings: json!(["CHANNEL", "SUBTYPE"]),
            expected: vec![(
                json!({ "Channel": CHAT_CHANNEL, "Subtype": "connect:Guide" }),
                1.0,
            )],
        },
        DimensionCase {
            case: "grouped by the queue its contacts are waiting in",
            filters: json!({ "Queues": [queue_id.clone()] }),
            groupings: json!(["QUEUE"]),
            expected: vec![(
                json!({ "Queue": { "Id": queue_id.clone(), "Arn": queue_arn.clone() } }),
                2.0,
            )],
        },
        DimensionCase {
            case: "filtered to a queue its contacts are not waiting in",
            filters: json!({ "Queues": [ABSENT_ID] }),
            groupings: json!(["QUEUE"]),
            expected: Vec::new(),
        },
        DimensionCase {
            case: "grouped by a dimension no record carries",
            filters: json!({ "Queues": [queue_id.clone()], "Channels": [CHAT_CHANNEL] }),
            groupings: json!(["AGENT_STATUS"]),
            expected: Vec::new(),
        },
        DimensionCase {
            case: "filtered to a channel no contact was started on",
            filters: json!({ "Queues": [queue_id.clone()], "Channels": ["TASK"] }),
            groupings: json!(["CHANNEL"]),
            expected: Vec::new(),
        },
        DimensionCase {
            case: "filtered to a subtype no contact carries",
            filters: json!({
                "Queues": [queue_id.clone()],
                "Channels": [CHAT_CHANNEL],
                "Subtypes": ["connect:SMS"],
            }),
            groupings: json!(["SUBTYPE"]),
            expected: Vec::new(),
        },
    ];

    for row in rows {
        let DimensionCase {
            case,
            filters,
            groupings,
            expected,
        } = row;
        let answer = connect
            .metric_data(
                &instance_id,
                Connect::metric_body(start, end, filters, groupings),
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} {}",
            answer.status, answer.body
        );
        let reported = results(&answer);
        assert_eq!(
            reported.len(),
            expected.len(),
            "case {case:?}: expected {} result(s), got {}",
            expected.len(),
            answer.body
        );
        assert!(
            answer.body["NextToken"].is_null(),
            "case {case:?}: the only page carries no NextToken, got {}",
            answer.body
        );
        for (position, (reported_row, (dimensions, queued))) in
            reported.iter().zip(expected.iter()).enumerate()
        {
            assert_eq!(
                &reported_row["Dimensions"], dimensions,
                "case {case:?} row {position}: expected the dimensions {dimensions}, got \
                 {reported_row}"
            );
            assert_eq!(
                value_of_row(reported_row, "CONTACTS_QUEUED"),
                Some(*queued),
                "case {case:?} row {position}: expected CONTACTS_QUEUED {queued}, got \
                 {reported_row}"
            );
        }
    }

    // A window before every contact of the instance holds no data at all.
    let earlier = connect
        .metric_data(
            &instance_id,
            Connect::metric_body(
                anchor - 6 * interval,
                anchor - 5 * interval,
                json!({ "Queues": [queue_id], "Channels": [CHAT_CHANNEL] }),
                json!([]),
            ),
        )
        .await;
    assert!(
        results(&earlier).is_empty(),
        "case a window before every contact: expected an empty result list, got {}",
        earlier.body
    );
}

/// RULE: each requested metric is reported back exactly as the request named it, with the value
/// counted off the contacts of its row — the arrivals, the disconnections and their waiting
/// time — and a metric measuring what an agent did with a contact is zero, because no operation
/// of this service hands a contact to an agent.
#[tokio::test]
async fn a_metric_carries_the_value_the_contacts_of_its_row_account_for() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("metric-values"))
        .await;
    let queue_id = connect.a_queue_id(&instance_id).await;
    let anchor = anchor();
    let interval = METRIC_WINDOW_INTERVAL.as_secs();
    let (start, end) = (anchor - 2 * interval, anchor);

    // (case, the contacts of the instance, the expected value of each metric). The rows span
    // what a contact can be relative to the window: arrived and disconnected inside it,
    // arrived inside it and still running, disconnected inside it having arrived before it,
    // and wholly outside it.
    let rows: Vec<ValueCase> = vec![
        ValueCase {
            case: "no contact at all",
            contacts: Vec::new(),
            expected: vec![("CONTACTS_QUEUED", 0.0)],
        },
        ValueCase {
            case: "one that arrived and was disconnected inside the window",
            contacts: vec![(anchor - 300, anchor - 240, None)],
            expected: vec![
                ("CONTACTS_QUEUED", 1.0),
                ("CONTACTS_ABANDONED", 1.0),
                ("ABANDON_TIME", 60.0),
                ("CONTACTS_HANDLED", 0.0),
            ],
        },
        ValueCase {
            case: "one that arrived inside the window and is still running",
            contacts: vec![(anchor - 300, anchor + 3_600, None)],
            expected: vec![
                ("CONTACTS_QUEUED", 1.0),
                ("CONTACTS_ABANDONED", 0.0),
                ("ABANDON_TIME", 0.0),
            ],
        },
        ValueCase {
            case: "one disconnected inside the window that arrived before it",
            contacts: vec![(anchor - 3 * interval, anchor - 60, None)],
            expected: vec![
                ("CONTACTS_QUEUED", 0.0),
                ("CONTACTS_ABANDONED", 1.0),
                ("ABANDON_TIME", 840.0),
            ],
        },
        ValueCase {
            case: "two disconnected inside it, waiting a minute and three",
            contacts: vec![
                (anchor - 300, anchor - 240, None),
                (anchor - 400, anchor - 220, None),
            ],
            expected: vec![
                ("CONTACTS_QUEUED", 2.0),
                ("CONTACTS_ABANDONED", 2.0),
                ("ABANDON_TIME", 120.0),
            ],
        },
        ValueCase {
            case: "one wholly before the window",
            contacts: vec![(anchor - 6 * interval, anchor - 5 * interval, None)],
            expected: vec![("CONTACTS_QUEUED", 0.0)],
        },
    ];

    for row in rows {
        let ValueCase {
            case,
            contacts,
            expected,
        } = row;
        connect.seed_contacts(&instance_id, &contacts);
        let answer = connect
            .metric_data(
                &instance_id,
                Connect::metric_body(
                    start,
                    end,
                    json!({ "Queues": [queue_id.clone()], "Channels": [CHAT_CHANNEL] }),
                    json!([]),
                ),
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} {}",
            answer.status, answer.body
        );
        let reports_data = expected.iter().any(|(_, value)| *value > 0.0);
        if !reports_data {
            assert!(
                results(&answer).is_empty(),
                "case {case:?}: a window holding no contact reports no result, got {}",
                answer.body
            );
            continue;
        }
        for (name, value) in expected {
            assert_eq!(
                value_of(&answer, name),
                Some(value),
                "case {case:?}: expected {name} {value}, got {}",
                answer.body
            );
        }
        // Every requested metric is reported back under the identity the request gave it.
        let collections = answer.body["MetricResults"][0]["Collections"].clone();
        assert_eq!(
            collections.as_array().map(Vec::len),
            Some(4),
            "case {case:?}: every requested metric is reported, got {collections}"
        );
        assert_eq!(
            collections[2]["Metric"],
            json!({ "Name": "ABANDON_TIME", "Statistic": "AVG", "Unit": "SECONDS" }),
            "case {case:?}: the metric is reported as the request named it, got {collections}"
        );
    }
}

/// RULE: `MaxResults` cuts the report into pages with a `NextToken` exactly while rows remain,
/// and a token that names no position in THIS report is refused rather than read as a restart.
#[tokio::test]
async fn pages_are_cut_by_max_results_and_resumed_only_from_this_reports_token() {
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("metric-pages")).await;
    let queue_id = connect.a_queue_id(&instance_id).await;
    let anchor = anchor();
    let interval = METRIC_WINDOW_INTERVAL.as_secs();
    let (start, end) = (anchor - 2 * interval, anchor);

    // Three subtypes, so a report grouped by subtype has three rows to page over.
    let subtypes = ["connect:Guide", "connect:SMS", "connect:WhatsApp"];
    connect.seed_contacts(
        &instance_id,
        &[
            (anchor - 300, anchor - 240, Some(subtypes[0])),
            (anchor - 300, anchor - 240, Some(subtypes[1])),
            (anchor - 300, anchor - 240, Some(subtypes[2])),
        ],
    );
    let body = |max_results: Option<i64>| -> Value {
        let mut body = Connect::metric_body(
            start,
            end,
            json!({ "Queues": [queue_id.clone()], "Channels": [CHAT_CHANNEL] }),
            json!(["SUBTYPE"]),
        );
        if let Some(max_results) = max_results {
            body["MaxResults"] = json!(max_results);
        }
        body
    };

    // Every page size from one row to one past the whole report: the pages always add up to
    // the same three rows, and a NextToken is handed back exactly while rows remain.
    for page_size in 1..=4 {
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut request = body(Some(page_size));
            if let Some(token) = token.as_deref() {
                request["NextToken"] = json!(token);
            }
            let answer = connect.metric_data(&instance_id, request).await;
            assert_eq!(
                answer.status, 200,
                "case maxResults={page_size} page {pages}: got {} {}",
                answer.status, answer.body
            );
            let page = results(&answer);
            assert!(
                page.len() <= usize::try_from(page_size).expect("a positive page size"),
                "case maxResults={page_size} page {pages}: a page holds at most {page_size}, got {}",
                answer.body
            );
            for row in &page {
                seen.push(
                    row["Dimensions"]["Subtype"]
                        .as_str()
                        .unwrap_or_else(|| panic!("a subtype-grouped row names its subtype, got {row}"))
                        .to_string(),
                );
            }
            token = answer.body["NextToken"].as_str().map(str::to_string);
            let remaining = 3 - seen.len();
            assert_eq!(
                token.is_some(),
                remaining > 0,
                "case maxResults={page_size} page {pages}: expected a NextToken while rows \
                 remain ({remaining} left), got {}",
                answer.body
            );
            pages += 1;
            assert!(
                pages < 8,
                "case maxResults={page_size}: the walk did not terminate"
            );
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            seen,
            subtypes.to_vec(),
            "case maxResults={page_size}: every page together reports the whole report"
        );
    }

    // A token of a page of THIS report, used with the parameters that issued it, resumes it.
    let first = connect.metric_data(&instance_id, body(Some(1))).await;
    let token = first.body["NextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a truncated page carries a NextToken, got {}", first.body))
        .to_string();

    // (case, the token sent). The rows span the forms a token that names no position in this
    // report can take: text no cursor is, hex that decodes to no cursor, a token of a page of
    // this report used with other parameters, and one of another operation's scans.
    let rows: Vec<(&str, String, Value)> = vec![
        ("text no cursor of this service is", "not-a-token".to_string(), body(Some(1))),
        ("an odd hex length", "abc".to_string(), body(Some(1))),
        ("hex that decodes to no cursor", "ffff".to_string(), body(Some(1))),
        (
            "a cursor another operation's scan issued",
            service_com_amazonaws_connect_amazonconnectservice::state::encode_page_token(
                "connect:Guide",
            ),
            body(Some(1)),
        ),
        (
            "this report's token with another page size",
            token.clone(),
            body(Some(2)),
        ),
        (
            // This report's own token with only its instant replaced by one the clock cannot
            // represent: the digest still matches, so the refusal has to come from the instant.
            "this report's token carrying an instant the clock cannot represent",
            {
                let decoded = connect_state::decode_page_token(&token)
                    .unwrap_or_else(|| panic!("the token this report issued decodes, got {token}"));
                let rest = decoded
                    .split_once(':')
                    .map(|(_, rest)| rest.to_string())
                    .unwrap_or_default();
                connect_state::encode_page_token(&format!("{}:{rest}", u64::MAX))
            },
            body(Some(1)),
        ),
        (
            "this report's token with no grouping at all",
            token.clone(),
            {
                let mut other = body(Some(1));
                other["Groupings"] = json!([]);
                other
            },
        ),
    ];

    for (case, forged, mut request) in rows {
        request["NextToken"] = json!(forged);
        let answer = connect.metric_data(&instance_id, request).await;
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (400, INVALID_REQUEST_SHAPE),
            "case {case:?}: expected HTTP 400 {INVALID_REQUEST_SHAPE}, got {} {}",
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.body["Message"].as_str(),
            Some(NEXT_TOKEN_NOT_ISSUED_MESSAGE),
            "case {case:?}: expected the token refusal's sentence, got {}",
            answer.body
        );
    }

    // And the token of this report, with the parameters that issued it, reports the rest of it.
    let mut resumed = body(Some(1));
    resumed["NextToken"] = json!(token);
    let answer = connect.metric_data(&instance_id, resumed).await;
    assert_eq!(
        results(&answer)
            .first()
            .map(|row| row["Dimensions"]["Subtype"].clone()),
        Some(json!(subtypes[1])),
        "case the token of this report: expected the row after the first, got {}",
        answer.body
    );
}

/// RULE, end to end: a contact this service really started is one the report counts — the chat
/// `StartChatContact` minted is reported under the channel it was started on.
#[tokio::test]
async fn a_chat_this_service_started_is_counted_by_the_report() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("metric-round-trip"))
        .await;
    let flow_id = connect.flow_id(&instance_id, "greeting").await;
    let queue_id = connect.a_queue_id(&instance_id).await;
    let anchor = anchor();
    let interval = METRIC_WINDOW_INTERVAL.as_secs();
    let filters = json!({ "Queues": [queue_id], "Channels": [CHAT_CHANNEL] });

    // The window the chat is started inside: the interval that is running now.
    let (start, end) = (anchor, anchor + interval);
    let before = connect
        .metric_data(
            &instance_id,
            Connect::metric_body(start, end, filters.clone(), json!(["CHANNEL"])),
        )
        .await;
    assert!(
        results(&before).is_empty(),
        "before any chat: expected an empty result list, got {}",
        before.body
    );

    for (case, expected) in [("the first chat", 1.0), ("a second chat", 2.0)] {
        connect.start_chat(&instance_id, &flow_id, "Customer Pat").await;
        let answer = connect
            .metric_data(
                &instance_id,
                Connect::metric_body(start, end, filters.clone(), json!(["CHANNEL"])),
            )
            .await;
        assert_eq!(
            answer.body["MetricResults"][0]["Dimensions"],
            json!({ "Channel": CHAT_CHANNEL }),
            "case {case:?}: expected the chat channel's row, got {}",
            answer.body
        );
        assert_eq!(
            value_of(&answer, "CONTACTS_QUEUED"),
            Some(expected),
            "case {case:?}: expected CONTACTS_QUEUED {expected}, got {}",
            answer.body
        );
        assert_eq!(
            value_of(&answer, "CONTACTS_HANDLED"),
            Some(0.0),
            "case {case:?}: no agent handled it, got {}",
            answer.body
        );
    }

    // Reading the report twice reports the same thing: nothing about it is consumed.
    let first = connect
        .metric_data(
            &instance_id,
            Connect::metric_body(start, end, filters.clone(), json!(["CHANNEL"])),
        )
        .await;
    let again = connect
        .metric_data(
            &instance_id,
            Connect::metric_body(start, end, filters, json!(["CHANNEL"])),
        )
        .await;
    assert_eq!(
        first.body["MetricResults"], again.body["MetricResults"],
        "a second read reports the same results, got {} then {}",
        first.body, again.body
    );
}

/// RULE: how many metrics one report counts is bounded by this service, so a list at the bound
/// is counted and one past it is refused 400 `InvalidParameterException` naming that member —
/// which is what keeps the answer a single request can drive bounded, since every result of a
/// page reports every metric asked for.
#[tokio::test]
async fn the_metric_list_is_bounded_and_a_list_past_the_bound_is_refused() {
    let connect = Connect::new();
    let (instance_id, _) = connect
        .create_instance(connect_managed("metric-list-bound"))
        .await;
    let queue_id = connect.a_queue_id(&instance_id).await;
    let anchor = anchor();
    let interval = METRIC_WINDOW_INTERVAL.as_secs();
    connect.seed_contacts(&instance_id, &[(anchor - 300, anchor - 240, None)]);

    // A list of `count` metrics, all of the model's own vocabulary.
    let metric_list = |count: usize| -> Value {
        Value::Array(
            (0..count)
                .map(|_| metric("CONTACTS_QUEUED", "SUM", "COUNT"))
                .collect(),
        )
    };
    let body = |count: usize| -> Value {
        let mut body = Connect::metric_body(
            anchor - 2 * interval,
            anchor,
            json!({ "Queues": [queue_id.clone()], "Channels": [CHAT_CHANNEL] }),
            json!([]),
        );
        body["HistoricalMetrics"] = metric_list(count);
        body
    };

    // Both ends of the bound, then one past it.
    for count in [1, HISTORICAL_METRICS_PER_REQUEST_MAXIMUM] {
        let answer = connect.metric_data(&instance_id, body(count)).await;
        assert_eq!(
            answer.status, 200,
            "case {count} metrics: expected the list counted, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.body["MetricResults"][0]["Collections"]
                .as_array()
                .map(Vec::len),
            Some(count),
            "case {count} metrics: every metric asked for is reported, got {}",
            answer.body
        );
    }

    let answer = connect
        .metric_data(
            &instance_id,
            body(HISTORICAL_METRICS_PER_REQUEST_MAXIMUM + 1),
        )
        .await;
    assert_eq!(
        (answer.status, answer.error_code.as_str()),
        (400, INVALID_PARAMETER_SHAPE),
        "case one metric past the bound: expected HTTP 400 {INVALID_PARAMETER_SHAPE}, got {} {}",
        answer.status,
        answer.body
    );
    assert_eq!(
        answer.body["Message"].as_str(),
        Some(format!("Invalid parameter: {HISTORICAL_METRICS_PARAMETER}").as_str()),
        "case one metric past the bound: expected the refusal to name that member, got {}",
        answer.body
    );
}
