// SPDX-License-Identifier: CC0-1.0

//! WHAT the real-time metric endpoint reports, driven over HTTP through the same
//! `MultiServiceRouter` the emulator serves with.
//!
//! RULE under test: `GetCurrentMetricData` reports the real-time metrics of one instance off the
//! contacts that instance is holding RIGHT NOW — one result per set of dimension values those
//! contacts carry, each reporting every metric the request asked for, with a value counted off
//! those contacts where this service records what the metric measures, the count of none where it
//! records nothing that could be counted, and no value at all where the metric cannot be
//! calculated from what is stored. An instance holding nothing waiting reports an empty result
//! list. The results are cut into pages by `MaxResults` and ordered by the metric the request
//! sorts on, and reporting them changes nothing a later caller sees.
//!
//! Each suite is driven over a TABLE spanning what its rule generalises over — the grouping, the
//! metric, how many contacts a dimension holds, the sort order and the page — rather than over one
//! row.

use serde_json::{json, Value};
use service_com_amazonaws_connect_amazonconnectservice::ops::types::CURRENT_METRIC_NAME_VALUES;
use service_com_amazonaws_connect_amazonconnectservice::state::{
    self as connect_state, INVALID_NEXT_TOKEN_MESSAGE,
};

use super::harness::{connect_managed, Answer, Connect, ABSENT_ID, FLOW_CONTENT};

/// The modelled errors this endpoint answers.
const INVALID_PARAMETER_SHAPE: &str = "InvalidParameterException";
/// See [`INVALID_PARAMETER_SHAPE`].
const INVALID_REQUEST_SHAPE: &str = "InvalidRequestException";
/// See [`INVALID_PARAMETER_SHAPE`].
const NOT_FOUND_SHAPE: &str = "ResourceNotFoundException";

/// The two subtypes a chat is started with below, from `StartChatContact`'s own documentation of
/// the `connect:Subtype` segment attribute.
const GUIDE_SUBTYPE: &str = "connect:Guide";
/// See [`GUIDE_SUBTYPE`].
const SMS_SUBTYPE: &str = "connect:SMS";

/// A `CurrentMetrics` entry, in the unit the model publishes for that metric
/// (`smithy_query(query="doc",shape="GetCurrentMetricDataRequest",member="CurrentMetrics")`).
fn metric(name: &str, unit: &str) -> Value {
    json!({ "Name": name, "Unit": unit })
}

/// The metrics every report below asks for: the two kinds of waiting this service records, one of
/// agents it records nothing of, and one that cannot be calculated from what is stored at all.
fn metrics() -> Value {
    json!([
        metric("CONTACTS_IN_QUEUE", "COUNT"),
        metric("OLDEST_CONTACT_AGE", "SECONDS"),
        metric("AGENTS_ONLINE", "COUNT"),
        metric("ESTIMATED_WAIT_TIME", "SECONDS"),
    ])
}

/// A `GetCurrentMetricData` body narrowing to `queue_id` and grouping by `groupings`.
fn current_body(queue_id: &str, groupings: Value) -> Value {
    json!({
        "Filters": { "Queues": [queue_id] },
        "Groupings": groupings,
        "CurrentMetrics": metrics(),
    })
}

impl Connect {
    /// `GetCurrentMetricData`: `POST /metrics/current/{InstanceId}`.
    async fn rt_metric_data(&self, instance_id: &str, body: Value) -> Answer {
        self.send_answer("POST", &format!("/metrics/current/{instance_id}"), Some(body))
            .await
    }

    /// A flow of `instance_id` a chat can be started through, by its identifier.
    async fn rt_flow_id(&self, instance_id: &str, name: &str) -> String {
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

    /// `StartChatContact` through `flow_id`, carrying `subtype` as the contact's
    /// `connect:Subtype` segment attribute, and handing back the contact id it minted.
    async fn rt_start_chat(
        &self,
        instance_id: &str,
        flow_id: &str,
        display_name: &str,
        subtype: Option<&str>,
    ) -> String {
        let mut body = json!({
            "InstanceId": instance_id,
            "ContactFlowId": flow_id,
            "ParticipantDetails": { "DisplayName": display_name },
        });
        if let Some(subtype) = subtype {
            body["SegmentAttributes"] = json!({ "connect:Subtype": { "ValueString": subtype } });
        }
        let answer = self.send_answer("PUT", "/contact/chat", Some(body)).await;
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

    /// `StopContact`, asserting success.
    async fn rt_stop_contact(&self, instance_id: &str, contact_id: &str) {
        let answer = self
            .send_answer(
                "POST",
                "/contact/stop",
                Some(json!({ "InstanceId": instance_id, "ContactId": contact_id })),
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "StopContact {contact_id}: got {} {}",
            answer.status, answer.body
        );
    }
}

/// The results of a report, in the order it reported them.
fn results(answer: &Answer) -> Vec<Value> {
    answer.body["MetricResults"]
        .as_array()
        .unwrap_or_else(|| panic!("MetricResults is always a list, got {}", answer.body))
        .clone()
}

/// The `Collections` entry for the metric `name` in one result row.
fn collection_of<'row>(row: &'row Value, name: &str) -> &'row Value {
    row["Collections"]
        .as_array()
        .unwrap_or_else(|| panic!("a result carries its Collections, got {row}"))
        .iter()
        .find(|collection| collection["Metric"]["Name"] == json!(name))
        .unwrap_or_else(|| panic!("every result reports {name}, got {row}"))
}

/// The value of the metric `name` in one result row, or `None` for a metric reported with no
/// value at all.
fn value_of_row(row: &Value, name: &str) -> Option<f64> {
    collection_of(row, name)["Value"].as_f64()
}

/// The text of a refusal, under whichever key the operation's own plane carries it.
fn message_of(answer: &Answer) -> Option<&str> {
    answer
        .body
        .get("Message")
        .or_else(|| answer.body.get("message"))
        .and_then(Value::as_str)
}

/// RULE: an instance holding nothing waiting reports an empty result list — the case the operation
/// documents ("MetricResult list is empty: The request cannot find any data in the system") — with
/// the instant it was answered at, a total count of none and no page beyond it.
#[tokio::test]
async fn an_instance_with_nothing_waiting_reports_an_empty_report() {
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("rt-empty")).await;
    let (queue_id, _) = connect.born_queue(&instance_id).await;

    // The rows span the groupings a report of this service can aggregate by, including none at
    // all: an instance holding no contact fills a result under none of them.
    for groupings in [json!([]), json!(["QUEUE"]), json!(["QUEUE", "CHANNEL"])] {
        let answer = connect
            .rt_metric_data(
                &instance_id,
                current_body(&queue_id, groupings.clone()),
            )
            .await;
        let case = format!("grouped by {groupings}");
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the report, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            results(&answer),
            Vec::<Value>::new(),
            "case {case:?}: expected an empty result list, got {}",
            answer.body
        );
        assert_eq!(
            answer.body["ApproximateTotalCount"].as_i64(),
            Some(0),
            "case {case:?}: expected a total count of none, got {}",
            answer.body
        );
        assert!(
            answer.body["DataSnapshotTime"].is_number(),
            "case {case:?}: expected the instant the report was taken at, got {}",
            answer.body
        );
        assert!(
            answer.body.get("NextToken").is_none(),
            "case {case:?}: a report with no result has no page beyond it, got {}",
            answer.body
        );
    }
}

/// RULE: each result reports every metric the request asked for, with the value the contacts
/// waiting under its dimensions account for: the two kinds of waiting this service records are
/// counted off them, a metric of agents counts the none this service seats, and one that cannot be
/// calculated from what is stored carries no value at all.
#[tokio::test]
async fn each_metric_reports_what_the_waiting_contacts_account_for() {
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("rt-values")).await;
    let (queue_id, queue_arn) = connect.born_queue(&instance_id).await;
    let flow_id = connect.rt_flow_id(&instance_id, "RealTime").await;

    // One contact, then two, then three: the count a report answers follows the contacts the
    // instance is holding rather than any resource it was asked about.
    let mut started = Vec::new();
    for expected in 1..=3u32 {
        started.push(
            connect
                .rt_start_chat(
                    &instance_id,
                    &flow_id,
                    &format!("Waiting {expected}"),
                    Some(GUIDE_SUBTYPE),
                )
                .await,
        );
        let answer = connect
            .rt_metric_data(
                &instance_id,
                current_body(&queue_id, json!(["QUEUE"])),
            )
            .await;
        let rows = results(&answer);
        assert_eq!(
            rows.len(),
            1,
            "case {expected} waiting: one queue holds them all, got {}",
            answer.body
        );
        assert_eq!(
            value_of_row(&rows[0], "CONTACTS_IN_QUEUE"),
            Some(f64::from(expected)),
            "case {expected} waiting: expected {expected} in queue, got {}",
            answer.body
        );
        assert_eq!(
            rows[0]["Dimensions"]["Queue"],
            json!({ "Id": queue_id, "Arn": queue_arn }),
            "case {expected} waiting: expected the queue they wait in, got {}",
            answer.body
        );
        assert_eq!(
            value_of_row(&rows[0], "AGENTS_ONLINE"),
            Some(0.0),
            "case {expected} waiting: this service seats no agent, got {}",
            answer.body
        );
        assert_eq!(
            value_of_row(&rows[0], "ESTIMATED_WAIT_TIME"),
            None,
            "case {expected} waiting: a metric nothing can calculate carries no value, got {}",
            answer.body
        );
        assert!(
            value_of_row(&rows[0], "OLDEST_CONTACT_AGE").is_some_and(|age| age >= 0.0),
            "case {expected} waiting: expected an age of the oldest of them, got {}",
            answer.body
        );
        assert_eq!(
            answer.body["ApproximateTotalCount"].as_i64(),
            Some(1),
            "case {expected} waiting: expected the one result the report holds, got {}",
            answer.body
        );
    }

    // A contact a call has ENDED is no longer waiting, so the count follows it down as well.
    for (ended, remaining) in started.iter().zip([2.0, 1.0, 0.0]) {
        connect.rt_stop_contact(&instance_id, ended).await;
        let answer = connect
            .rt_metric_data(
                &instance_id,
                current_body(&queue_id, json!(["QUEUE"])),
            )
            .await;
        let rows = results(&answer);
        let counted = rows
            .first()
            .and_then(|row| value_of_row(row, "CONTACTS_IN_QUEUE"))
            .unwrap_or(0.0);
        assert_eq!(
            counted, remaining,
            "case one more contact ended: expected {remaining} still waiting, got {}",
            answer.body
        );
    }
    // With nothing left waiting there is no result to report at all.
    let answer = connect
        .rt_metric_data(
            &instance_id,
            current_body(&queue_id, json!(["QUEUE"])),
        )
        .await;
    assert_eq!(
        results(&answer),
        Vec::<Value>::new(),
        "case every contact ended: expected an empty result list, got {}",
        answer.body
    );
}

/// RULE: a result is reported under the dimension values its contacts carry, in the order the
/// request listed its groupings — and a request that grouped by nothing reports the one summary,
/// which carries no dimensions at all.
#[tokio::test]
async fn a_result_carries_the_dimensions_its_contacts_fill() {
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("rt-dimensions")).await;
    let (queue_id, queue_arn) = connect.born_queue(&instance_id).await;
    let flow_id = connect.rt_flow_id(&instance_id, "Dimensions").await;
    connect
        .rt_start_chat(&instance_id, &flow_id, "Guide", Some(GUIDE_SUBTYPE))
        .await;

    // (case, groupings, the Dimensions the one result must carry). The rows span the dimensions a
    // contact of this service carries, one at a time and two together, plus no grouping at all.
    let rows: Vec<(&str, Value, Value)> = vec![
        ("no grouping at all", json!([]), Value::Null),
        (
            "the queue it waits in",
            json!(["QUEUE"]),
            json!({ "Id": queue_id.clone(), "Arn": queue_arn.clone() }),
        ),
        ("the channel it was started on", json!(["CHANNEL"]), json!("CHAT")),
        ("its channel subtype", json!(["SUBTYPE"]), json!(GUIDE_SUBTYPE)),
        (
            "the queue and the channel together",
            json!(["QUEUE", "CHANNEL"]),
            json!({ "Id": queue_id.clone(), "Arn": queue_arn.clone() }),
        ),
    ];

    for (case, groupings, expected) in rows {
        let answer = connect
            .rt_metric_data(
                &instance_id,
                current_body(&queue_id, groupings.clone()),
            )
            .await;
        let rows = results(&answer);
        assert_eq!(
            rows.len(),
            1,
            "case {case:?}: one contact fills one result, got {}",
            answer.body
        );
        let dimensions = &rows[0]["Dimensions"];
        match groupings.as_array().map(Vec::len).unwrap_or_default() {
            0 => assert!(
                dimensions.is_null(),
                "case {case:?}: a summary carries no dimensions, got {}",
                answer.body
            ),
            _ => {
                let grouping = groupings[0].as_str().expect("a grouping");
                let member = match grouping {
                    "QUEUE" => "Queue",
                    "CHANNEL" => "Channel",
                    "SUBTYPE" => "Subtype",
                    other => panic!("case {case:?}: no dimension member for {other}"),
                };
                assert_eq!(
                    dimensions[member], expected,
                    "case {case:?}: expected the {member} dimension, got {}",
                    answer.body
                );
            }
        }
        if groupings == json!(["QUEUE", "CHANNEL"]) {
            assert_eq!(
                dimensions["Channel"],
                json!("CHAT"),
                "case {case:?}: both groupings are reported, got {}",
                answer.body
            );
        }
    }
}

/// RULE: the results are cut into pages by `MaxResults`, with a `NextToken` handed back only while
/// results remain; the token resumes the same report, every page reports the whole report's total
/// count, and the pages together are every result exactly once.
#[tokio::test]
async fn the_results_are_paged_and_the_token_resumes_the_report() {
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("rt-pages")).await;
    let (queue_id, _) = connect.born_queue(&instance_id).await;
    let flow_id = connect.rt_flow_id(&instance_id, "Pages").await;
    for (name, subtype) in [
        ("Guide one", GUIDE_SUBTYPE),
        ("Guide two", GUIDE_SUBTYPE),
        ("Sms one", SMS_SUBTYPE),
    ] {
        connect
            .rt_start_chat(&instance_id, &flow_id, name, Some(subtype))
            .await;
    }

    let mut body = current_body(&queue_id, json!(["SUBTYPE"]));
    body["MaxResults"] = json!(1);
    let first = connect
        .rt_metric_data(&instance_id, body.clone())
        .await;
    assert_eq!(
        first.status, 200,
        "case the first page: got {} {}",
        first.status, first.body
    );
    let page = results(&first);
    assert_eq!(
        page.len(),
        1,
        "case the first page: MaxResults=1 cuts one result, got {}",
        first.body
    );
    assert_eq!(
        first.body["ApproximateTotalCount"].as_i64(),
        Some(2),
        "case the first page: the count is of the whole report, got {}",
        first.body
    );
    let token = first.body["NextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a truncated page carries a NextToken, got {}", first.body))
        .to_string();

    let mut resumed_body = body.clone();
    resumed_body["NextToken"] = json!(token);
    let resumed = connect.rt_metric_data(&instance_id, resumed_body).await;
    assert_eq!(
        resumed.status, 200,
        "case the page the token names: got {} {}",
        resumed.status, resumed.body
    );
    let rest = results(&resumed);
    assert_eq!(
        rest.len(),
        1,
        "case the page the token names: expected the one result left, got {}",
        resumed.body
    );
    assert!(
        resumed.body.get("NextToken").is_none(),
        "case the last page: no page remains beyond it, got {}",
        resumed.body
    );
    let walked: Vec<Value> = page
        .iter()
        .chain(rest.iter())
        .map(|row| row["Dimensions"]["Subtype"].clone())
        .collect();
    assert_eq!(
        walked,
        vec![json!(GUIDE_SUBTYPE), json!(SMS_SUBTYPE)],
        "case the walked report: expected every result exactly once, got {walked:?}"
    );

    // One page holding the whole report carries no token at all, whichever page size asks for it.
    for max_results in [2, 3, 100] {
        let mut whole = body.clone();
        whole["MaxResults"] = json!(max_results);
        let answer = connect.rt_metric_data(&instance_id, whole).await;
        assert_eq!(
            results(&answer).len(),
            2,
            "case MaxResults={max_results}: the whole report fits, got {}",
            answer.body
        );
        assert!(
            answer.body.get("NextToken").is_none(),
            "case MaxResults={max_results}: a whole report has no page beyond it, got {}",
            answer.body
        );
    }
}

/// RULE: the results are ordered by the metric the request sorts on, in the order it asks for, and
/// a request that sorts on nothing gets the order the member publishes as its default
/// (`AGENTS_ONLINE`, descending) — which this service records nothing of, so the results keep
/// their own dimension order.
#[tokio::test]
async fn the_sort_criteria_order_the_results() {
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("rt-sort")).await;
    let (queue_id, _) = connect.born_queue(&instance_id).await;
    let flow_id = connect.rt_flow_id(&instance_id, "Sort").await;
    // Two dimensions holding different numbers of waiting contacts, so an order by that number
    // is not the order their dimension keys already have.
    for (name, subtype) in [
        ("Guide one", GUIDE_SUBTYPE),
        ("Guide two", GUIDE_SUBTYPE),
        ("Sms one", SMS_SUBTYPE),
    ] {
        connect
            .rt_start_chat(&instance_id, &flow_id, name, Some(subtype))
            .await;
    }

    // (case, the sort criteria, the subtypes in the order the report must hold them).
    let rows: Vec<(&str, Option<Value>, Vec<&str>)> = vec![
        ("no criteria at all", None, vec![GUIDE_SUBTYPE, SMS_SUBTYPE]),
        (
            "descending by the contacts waiting",
            Some(json!([{ "SortByMetric": "CONTACTS_IN_QUEUE", "SortOrder": "DESCENDING" }])),
            vec![GUIDE_SUBTYPE, SMS_SUBTYPE],
        ),
        (
            "ascending by the contacts waiting",
            Some(json!([{ "SortByMetric": "CONTACTS_IN_QUEUE", "SortOrder": "ASCENDING" }])),
            vec![SMS_SUBTYPE, GUIDE_SUBTYPE],
        ),
        (
            "by a metric this service records nothing of",
            Some(json!([{ "SortByMetric": "AGENTS_AVAILABLE", "SortOrder": "ASCENDING" }])),
            vec![GUIDE_SUBTYPE, SMS_SUBTYPE],
        ),
    ];

    for (case, criteria, expected) in rows {
        let mut body = current_body(&queue_id, json!(["SUBTYPE"]));
        if let Some(criteria) = criteria {
            body["SortCriteria"] = criteria;
        }
        let answer = connect.rt_metric_data(&instance_id, body).await;
        let ordered: Vec<String> = results(&answer)
            .iter()
            .map(|row| row["Dimensions"]["Subtype"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            ordered, expected,
            "case {case:?}: expected {expected:?}, got {ordered:?} from {}",
            answer.body
        );
    }
}

/// RULE: a request this endpoint cannot act on is refused under the modelled error its own cause
/// is — the metric list, the unit a metric is asked for in, the order it is asked to sort by, the
/// filter and the instance each in their own words — rather than answered as a report.
#[tokio::test]
async fn a_request_this_endpoint_cannot_act_on_is_refused() {
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("rt-refusals")).await;
    let (queue_id, _) = connect.born_queue(&instance_id).await;

    // The unit each real-time metric is reported in, from the member's own catalog
    // (`smithy_query(query="doc",shape="GetCurrentMetricDataRequest",member="CurrentMetrics")`,
    // which states a `Unit:` line per metric: SECONDS for the two durations it publishes and
    // COUNT for every other metric of the set).
    let published = |name: &str| match name {
        "ESTIMATED_WAIT_TIME" | "OLDEST_CONTACT_AGE" => "SECONDS",
        _ => "COUNT",
    };

    // Every metric of the model's own vocabulary, asked for in each of the two units that catalog
    // uses: the one it publishes is reported, and the other is refused in the sentence that names
    // that metric and the unit to ask for.
    for name in CURRENT_METRIC_NAME_VALUES {
        for unit in ["COUNT", "SECONDS"] {
            let mut body = current_body(&queue_id, json!(["QUEUE"]));
            body["CurrentMetrics"] = json!([metric(name, unit)]);
            let answer = connect.rt_metric_data(&instance_id, body).await;
            if unit == published(name) {
                assert_eq!(
                    answer.status, 200,
                    "case {name:?} in the unit it publishes: expected the report, got {} {}",
                    answer.status, answer.body
                );
                continue;
            }
            let expected = format!(
                "The Unit specified for the metric does not match. The Unit for the metric \
                 {name} should be {}.",
                published(name)
            );
            assert_eq!(
                (answer.status, answer.error_code.as_str()),
                (400, INVALID_PARAMETER_SHAPE),
                "case {name:?} in {unit}: expected HTTP 400 {INVALID_PARAMETER_SHAPE}, got {} {}",
                answer.status,
                answer.body
            );
            assert_eq!(
                message_of(&answer),
                Some(expected.as_str()),
                "case {name:?} in {unit}: expected {expected:?}, got {}",
                answer.body
            );
        }
    }

    // (case, the body, the status and shape it is refused with). The rows span the other causes
    // this endpoint refuses: an empty metric list, an order it cannot sort by, a filter naming no
    // queue, and an instance this account does not hold.
    let rows: Vec<(&str, String, Value, u16, &str)> = vec![
        (
            "a metric list that arrived empty",
            instance_id.clone(),
            {
                let mut body = current_body(&queue_id, json!(["QUEUE"]));
                body["CurrentMetrics"] = json!([]);
                body
            },
            400,
            INVALID_REQUEST_SHAPE,
        ),
        (
            "an order on a metric the member publishes as unsortable",
            instance_id.clone(),
            {
                let mut body = current_body(&queue_id, json!(["QUEUE"]));
                body["SortCriteria"] = json!([{ "SortByMetric": "SLOTS_ACTIVE" }]);
                body
            },
            400,
            INVALID_PARAMETER_SHAPE,
        ),
        (
            "a filter naming no queue",
            instance_id.clone(),
            json!({ "Filters": { "Channels": ["CHAT"] }, "CurrentMetrics": metrics() }),
            400,
            INVALID_PARAMETER_SHAPE,
        ),
        (
            "an identifier of the minted form that names no instance",
            ABSENT_ID.to_string(),
            current_body(&queue_id, json!(["QUEUE"])),
            404,
            NOT_FOUND_SHAPE,
        ),
    ];

    for (case, label, body, status, shape) in rows {
        let answer = connect.rt_metric_data(&label, body).await;
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (status, shape),
            "case {case:?}: expected HTTP {status} {shape}, got {} {}",
            answer.status,
            answer.body
        );
        assert!(
            message_of(&answer).is_some_and(|text| !text.is_empty()),
            "case {case:?}: a refusal states its sentence, got {}",
            answer.body
        );
    }

    // The unsortable metrics are exactly the two the member names, so every other metric is an
    // order this endpoint reports in.
    for name in CURRENT_METRIC_NAME_VALUES {
        let mut body = current_body(&queue_id, json!(["QUEUE"]));
        body["SortCriteria"] = json!([{ "SortByMetric": name }]);
        let answer = connect.rt_metric_data(&instance_id, body).await;
        let expected = if connect_state::UNSORTABLE_CURRENT_METRICS.contains(name) {
            400
        } else {
            200
        };
        assert_eq!(
            answer.status, expected,
            "case sorting on {name:?}: expected HTTP {expected}, got {} {}",
            answer.status, answer.body
        );
    }
}

/// RULE: reporting is a READ — repeating it reports the same results, and the contacts it counted
/// are still readable through `DescribeContact` exactly as they were, so nothing a later caller
/// sees was changed by the report.
#[tokio::test]
async fn reporting_changes_nothing_a_later_caller_sees() {
    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("rt-read")).await;
    let (queue_id, _) = connect.born_queue(&instance_id).await;
    let flow_id = connect.rt_flow_id(&instance_id, "Read").await;
    let contact_id = connect
        .rt_start_chat(&instance_id, &flow_id, "Waiting", Some(GUIDE_SUBTYPE))
        .await;

    let body = current_body(&queue_id, json!(["QUEUE"]));
    let first = connect.rt_metric_data(&instance_id, body.clone()).await;
    for repeat in 1..=3 {
        let again = connect.rt_metric_data(&instance_id, body.clone()).await;
        assert_eq!(
            value_of_row(&results(&again)[0], "CONTACTS_IN_QUEUE"),
            value_of_row(&results(&first)[0], "CONTACTS_IN_QUEUE"),
            "case read {repeat}: expected the same count, got {}",
            again.body
        );
        assert_eq!(
            again.body["ApproximateTotalCount"],
            first.body["ApproximateTotalCount"],
            "case read {repeat}: expected the same total count, got {}",
            again.body
        );
    }

    let described = connect
        .send_answer(
            "GET",
            &format!("/contacts/{instance_id}/{contact_id}"),
            None,
        )
        .await;
    assert_eq!(
        described.status, 200,
        "case the contact after the report: expected it to be readable, got {} {}",
        described.status, described.body
    );
    assert!(
        described.body["Contact"]["DisconnectTimestamp"].is_null(),
        "case the contact after the report: reporting disconnects nothing, got {}",
        described.body
    );

    // And the token of a report still names no position in another, so the read above issued
    // nothing a later caller could resume from by accident.
    let mut forged = body.clone();
    forged["NextToken"] = json!("not-a-token");
    let refused = connect.rt_metric_data(&instance_id, forged).await;
    assert_eq!(
        message_of(&refused),
        Some(INVALID_NEXT_TOKEN_MESSAGE),
        "case a token this report never issued: expected the invalid-NextToken sentence, got {}",
        refused.body
    );
}
