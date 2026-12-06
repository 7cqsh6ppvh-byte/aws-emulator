// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the requests CloudWatch Logs SERVES at the edge of its published input
//! constraints — the ones the model snapshot would refuse.
//!
//! The rule under test: what a request is held to is the constraint the SERVICE publishes for
//! the member, which is not always the one the model snapshot declares, and a value the
//! published constraint admits is ANSWERED rather than refused. For a filter or a page size
//! that means the (possibly empty) page the filter selects — a page size past the largest page
//! a listing serves is served that largest page, a filter list longer than the snapshot's
//! maximum selects on the filters it names, and a filter value no resource matches selects
//! nothing — and for a resource identifier it means the resource the identifier names, with the
//! bound applied to the NAME the identifier carries rather than to the ARN form that carries it.
//! The same reading runs the other way: a constraint the service DOES apply and the boundary
//! walk cannot see — a map's keys — is applied by the operation, so a key outside the key
//! shape's own `@length` or `@pattern` is refused with the clause AWS states for that class.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so an answer
//! that is not computed from the shared store cannot pass.
//!
//! The tables span what the rules generalise over rather than one request: page sizes at the
//! published minimum, one past the largest page and far past it; filter lists at the snapshot's
//! maximum and past it; filter values inside and outside a modelled value set; identifiers at
//! the name bound, past it, and in the ARN form that is longer than the bound; tag keys at the
//! bound, past it and outside the key class; and a schedule start time on both sides of the
//! span the service takes.

use serde_json::{json, Map, Value};

use service_com_amazonaws_cloudwatchlogs_logs_20140328::state::{
    scheduled_query_not_found_message, too_many_suppressions_message,
    ComAmazonawsCloudwatchlogsLogs20140328State, MAX_EVALUATED_DATA_SOURCE_FILTERS,
    MAX_SUPPRESSIONS_PER_DETECTOR, MIN_PUBLISHED_PAGE_SIZE, SCHEDULE_START_TIME_GRACE_MS,
};

use crate::harness::{now_ms, report_anomaly, Logs, REGION};

/// The operations under test.
const AGGREGATE: &str = "ListAggregateLogGroupSummaries";
const LIST_GROUPS: &str = "ListLogGroups";
const LIST_ANOMALIES: &str = "ListAnomalies";
const DESCRIBE_QUERIES: &str = "DescribeQueries";
const UPDATE_ANOMALY: &str = "UpdateAnomaly";
const CREATE_QUERY: &str = "CreateScheduledQuery";
const GET_QUERY: &str = "GetScheduledQuery";
const UPDATE_QUERY: &str = "UpdateScheduledQuery";
const DELETE_QUERY: &str = "DeleteScheduledQuery";
const QUERY_HISTORY: &str = "GetScheduledQueryHistory";
const TAG_RESOURCE: &str = "TagResource";

/// The refusal codes the rules name.
const INVALID_PARAMETER: &str = "InvalidParameterException";
const VALIDATION: &str = "ValidationException";
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The `groupBy` every aggregate listing has to name, from
/// `ListAggregateLogGroupSummariesGroupBy`.
const GROUP_BY: &str = "DATA_SOURCE_NAME_AND_TYPE";

/// The largest page each of the two listings whose page size is published without a maximum
/// serves. Source: `ListAnomaliesLimit` and `ListLogGroupsRequestLimit`, each `@range(1, 50)`.
const LARGEST_PAGE: i64 = 50;

/// The `@length` maximum `DataSourceFilters` declares, which the live service does not hold a
/// listing to. Source: `smithy_query(query="shape",shape="DataSourceFilters")` — 1..5.
const MOST_DATA_SOURCE_FILTERS: usize = 5;

/// The `@length` bounds `ScheduledQueryName` and `ScheduledQueryIdentifier` declare. Source:
/// `smithy_query(query="shape",shape="ScheduledQueryIdentifier")` — 1..300.
const SHORTEST_NAME: usize = 1;
const LONGEST_NAME: usize = 300;

/// The `@length` maximum `TagKey` declares. Source:
/// `smithy_query(query="shape",shape="Tags")` — the map's key targets `TagKey`, `@length`
/// 1..128.
const LONGEST_TAG_KEY: usize = 128;

/// The IAM role a scheduled query executes under.
const ROLE: &str = "arn:aws:iam::000000000000:role/published-bounds-execution";

/// A schedule that parses, for the cases whose subject is not the schedule.
const SCHEDULE: &str = "rate(1 day)";

/// A `CreateScheduledQuery` body naming `name` plus whatever `extra` members a case adds.
fn create_query(name: &str, extra: Value) -> Value {
    let mut body = Map::new();
    body.insert("name".to_string(), json!(name));
    body.insert("queryLanguage".to_string(), json!("CWLI"));
    body.insert("queryString".to_string(), json!("fields @timestamp"));
    body.insert("scheduleExpression".to_string(), json!(SCHEDULE));
    body.insert("executionRoleArn".to_string(), json!(ROLE));
    for (member, value) in extra.as_object().into_iter().flatten() {
        body.insert(member.clone(), value.clone());
    }
    Value::Object(body)
}

/// The one clause form a refusal of a member states: the position and the requirement, with no
/// value — pinned here rather than built with the helper the handlers call.
fn clause(member: &str, requirement: &str) -> String {
    format!(
        "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
         {requirement}"
    )
}

/// The clause a map member whose KEYS failed their shape states: that shape's whole set,
/// inside `Map keys must satisfy constraint: [ … ]`.
fn tag_key_clause(member: &str) -> String {
    clause(
        member,
        &format!(
            "Map keys must satisfy constraint: [Member must have length less than or equal to \
             {LONGEST_TAG_KEY}, Member must have length greater than or equal to 1, Member must \
             satisfy regular expression pattern: ^([\\p{{L}}\\p{{Z}}\\p{{N}}_.:/=+\\-@]+)$]"
        ),
    )
}

/// A page size past the largest page a listing serves is SERVED — with a page of at most that
/// largest page — while one below the published minimum is refused on the member.
#[tokio::test]
async fn a_page_size_past_the_largest_page_is_served() {
    let logs = Logs::new();
    logs.ok("CreateLogGroup", &json!({"logGroupName": "bounds/aggregated"}))
        .await;

    // (case, the page size the request names): the smallest page, one past the largest, far
    // past it, and the largest value the member's `integer` can carry.
    let served: [(&str, i64); 4] = [
        ("the smallest page", i64::from(MIN_PUBLISHED_PAGE_SIZE)),
        ("one past the largest page", LARGEST_PAGE + 1),
        ("twenty times the largest page", LARGEST_PAGE * 20),
        ("the largest page size an integer carries", i64::from(i32::MAX)),
    ];
    for (case, limit) in served {
        for (operation, items, body) in [
            (
                AGGREGATE,
                "aggregateLogGroupSummaries",
                json!({"groupBy": GROUP_BY, "limit": limit}),
            ),
            (LIST_ANOMALIES, "anomalies", json!({"limit": limit})),
        ] {
            let page = logs.ok(operation, &body).await;
            let reported = page
                .get(items)
                .and_then(Value::as_array)
                .unwrap_or_else(|| {
                    panic!("case {case} on {operation}: a page of {items}, got {page}")
                });
            assert!(
                i64::try_from(reported.len()).unwrap_or(i64::MAX) <= LARGEST_PAGE,
                "case {case} on {operation}: expected a page of at most {LARGEST_PAGE} items, \
                 got {}",
                reported.len()
            );
        }
    }

    // (case, the page size): below the published minimum, which IS refused.
    let refused: [(&str, i64); 2] = [("no items at all", 0), ("a negative page", -1)];
    let expected = clause(
        "limit",
        &format!(
            "Member must have value greater than or equal to {MIN_PUBLISHED_PAGE_SIZE}"
        ),
    );
    for (case, limit) in refused {
        let (code, message) = logs
            .refusal(AGGREGATE, &json!({"groupBy": GROUP_BY, "limit": limit}))
            .await;
        assert_eq!(
            code, INVALID_PARAMETER,
            "case {case}: expected {INVALID_PARAMETER}, got {code} / {message}"
        );
        assert_eq!(
            message, expected,
            "case {case}: expected {expected:?}, got {message:?}"
        );
    }
}

/// A data-source filter list longer than the snapshot's maximum is SERVED: the listing selects
/// on the filters it names.
#[tokio::test]
async fn a_filter_list_past_the_snapshot_maximum_is_served() {
    let logs = Logs::new();
    logs.ok("CreateLogGroup", &json!({"logGroupName": "bounds/filtered"}))
        .await;

    // (case, how many data-source filters the request names): the maximum the snapshot
    // declares, one past it, and twice it.
    let counts: [(&str, usize); 3] = [
        ("as many filters as the snapshot admits", MOST_DATA_SOURCE_FILTERS),
        ("one filter past the snapshot's maximum", MOST_DATA_SOURCE_FILTERS + 1),
        ("twice the snapshot's maximum", MOST_DATA_SOURCE_FILTERS * 2),
    ];
    for (case, count) in counts {
        let filters: Vec<Value> = (0..count)
            .map(|index| json!({"name": format!("source-{index}"), "type": "LOGS"}))
            .collect();
        for (operation, items, body) in [
            (
                AGGREGATE,
                "aggregateLogGroupSummaries",
                json!({"groupBy": GROUP_BY, "dataSources": filters}),
            ),
            (LIST_GROUPS, "logGroups", json!({"dataSources": filters})),
        ] {
            let page = logs.ok(operation, &body).await;
            assert!(
                page.get(items).and_then(Value::as_array).is_some(),
                "case {case} on {operation}: expected a page of {items}, got {page}"
            );
        }
    }

    // A filter list the member states with NO filter in it selects nothing, and a filter
    // naming no data source at all is refused too: the member's own structure is judged, and
    // `DataSourceFilter$name` is `@required`.
    let expected = clause(
        "dataSources",
        "Member must have length greater than or equal to 1",
    );
    for (case, filters) in [("an empty filter list", json!([])), ("one empty filter", json!([{}]))] {
        for (operation, body) in [
            (
                AGGREGATE,
                json!({"groupBy": GROUP_BY, "dataSources": filters}),
            ),
            (LIST_GROUPS, json!({"dataSources": filters})),
        ] {
            let (code, message) = logs.refusal(operation, &body).await;
            assert_eq!(
                code, INVALID_PARAMETER,
                "case {case} on {operation}: expected {INVALID_PARAMETER}, got {code} / \
                 {message}"
            );
            if case == "an empty filter list" {
                assert_eq!(
                    message, expected,
                    "case {case} on {operation}: expected {expected:?}, got {message:?}"
                );
            }
        }
    }

    // The work one listing does stays bounded: a list past the ceiling this emulator holds it
    // to is refused, while one AT the ceiling is served.
    let expected = clause(
        "dataSources",
        &format!(
            "Member must have length less than or equal to {MAX_EVALUATED_DATA_SOURCE_FILTERS}"
        ),
    );
    for (case, count) in [
        ("the ceiling itself", MAX_EVALUATED_DATA_SOURCE_FILTERS),
        ("one filter past the ceiling", MAX_EVALUATED_DATA_SOURCE_FILTERS + 1),
    ] {
        let filters: Vec<Value> = (0..count)
            .map(|index| json!({"name": format!("source-{index}")}))
            .collect();
        for (operation, body) in [
            (
                AGGREGATE,
                json!({"groupBy": GROUP_BY, "dataSources": filters}),
            ),
            (LIST_GROUPS, json!({"dataSources": filters})),
        ] {
            if count <= MAX_EVALUATED_DATA_SOURCE_FILTERS {
                logs.ok(operation, &body).await;
                continue;
            }
            let (code, message) = logs.refusal(operation, &body).await;
            assert_eq!(
                code, INVALID_PARAMETER,
                "case {case} on {operation}: expected {INVALID_PARAMETER}, got {code} / \
                 {message}"
            );
            assert_eq!(
                message, expected,
                "case {case} on {operation}: expected {expected:?}, got {message:?}"
            );
        }
    }
}

/// The queries `DescribeQueries` reports for one filter, by `queryId`.
async fn described(logs: &Logs, body: &Value) -> Vec<String> {
    let page = logs.ok(DESCRIBE_QUERIES, body).await;
    page["queries"]
        .as_array()
        .unwrap_or_else(|| panic!("DescribeQueries reports a queries list, got {page}"))
        .iter()
        .filter_map(|query| query["queryId"].as_str().map(ToString::to_string))
        .collect()
}

/// `DescribeQueries` FILTERS: it resolves neither the log group its filter names nor the query
/// language, so a filter nothing matches is answered with an empty page while the filters that
/// do match still select.
#[tokio::test]
async fn a_query_listing_filters_rather_than_resolves() {
    let logs = Logs::new();
    const GROUP: &str = "bounds/queried";
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;
    let now_secs = now_ms() / 1_000 + 1;
    let started = logs
        .ok(
            "StartQuery",
            &json!({
                "logGroupName": GROUP,
                "startTime": now_secs - 60 * 60,
                "endTime": now_secs,
                "queryString": "fields @timestamp, @message",
            }),
        )
        .await;
    let id = started["queryId"]
        .as_str()
        .unwrap_or_else(|| panic!("StartQuery answers a queryId, got {started}"))
        .to_string();

    // (case, the filter, whether the started query is selected): a log group the account holds
    // none under and a query language no query used select nothing; the group and the language
    // the query itself carries select it.
    let rows: Vec<(&str, Value, bool)> = vec![
        ("the query's own log group", json!({"logGroupName": GROUP}), true),
        (
            "a log group the account does not hold",
            json!({"logGroupName": "bounds/no-such-group"}),
            false,
        ),
        (
            "the query language the query used",
            json!({"queryLanguage": "CWLI"}),
            true,
        ),
        (
            "a query language the model's enum declares, used by no query",
            json!({"queryLanguage": "PPL"}),
            false,
        ),
        (
            "a query language outside the model's enum, which narrows nothing",
            json!({"queryLanguage": "OPENSEARCH_PPL"}),
            true,
        ),
        (
            "a query language spelled in another case, which narrows nothing",
            json!({"queryLanguage": "cwli"}),
            true,
        ),
        (
            "a log group the account does not hold, beside a language it did use",
            json!({"logGroupName": "bounds/no-such-group", "queryLanguage": "CWLI"}),
            false,
        ),
    ];
    for (case, filter, selected) in rows {
        let reported = described(&logs, &filter).await;
        assert_eq!(
            reported.contains(&id),
            selected,
            "case {case}: expected the query {}selected by {filter}, got {reported:?}",
            if selected { "" } else { "not " }
        );
    }
}

/// Suppressing a PATTERN resolves nothing: the detector records the suppression under the
/// pattern id the request named, and an anomaly of that pattern reported afterwards is reported
/// suppressed. An `anomalyId` the detector has not reported is still a missing resource.
#[tokio::test]
async fn a_pattern_suppression_needs_no_reported_anomaly() {
    let logs = Logs::new();
    const GROUP: &str = "bounds/anomalies";
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;
    let (_, group_arn) = logs.group_arns(GROUP).await;
    let created = logs
        .ok(
            "CreateLogAnomalyDetector",
            &json!({"logGroupArnList": [group_arn]}),
        )
        .await;
    let detector = created["anomalyDetectorArn"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateLogAnomalyDetector answers an ARN, got {created}"))
        .to_string();

    // (case, the patternId the request suppresses): a `patternId` is `@length(32..32)`, so each
    // row is 32 characters of a different shape.
    let patterns: [(&str, String); 3] = [
        ("a pattern of digits", "0".repeat(32)),
        ("a pattern of letters", "a".repeat(32)),
        (
            "a pattern of letters and digits",
            format!("{}{}", "pattern0123456789", "abcdefghijklmno"),
        ),
    ];
    for (case, pattern) in &patterns {
        let (status, answered) = logs
            .call(
                UPDATE_ANOMALY,
                &json!({
                    "anomalyDetectorArn": detector,
                    "patternId": pattern,
                    "suppressionType": "INFINITE",
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case}: expected the suppression accepted, got {status} {answered}"
        );
    }

    // The suppression is BACKED: an anomaly of the first suppressed pattern, reported after the
    // call, is reported suppressed at the pattern level.
    let (_, pattern) = &patterns[0];
    let anomaly = "b".repeat(36);
    report_anomaly(&logs, &detector, &anomaly, pattern);
    let page = logs
        .ok(LIST_ANOMALIES, &json!({"anomalyDetectorArn": detector}))
        .await;
    let listed = page["anomalies"]
        .as_array()
        .unwrap_or_else(|| panic!("ListAnomalies returns anomalies, got {page}"))
        .clone();
    let reported = listed
        .iter()
        .find(|item| item["anomalyId"].as_str() == Some(anomaly.as_str()))
        .unwrap_or_else(|| panic!("the reported anomaly is listed, got {listed:?}"));
    assert_eq!(
        reported["suppressed"].as_bool(),
        Some(true),
        "case a pattern suppressed before the anomaly was reported: expected it suppressed, \
         got {reported}"
    );
    assert_eq!(
        reported["isPatternLevelSuppression"].as_bool(),
        Some(true),
        "case a pattern suppressed before the anomaly was reported: expected a pattern-level \
         suppression, got {reported}"
    );

    // An `anomalyId` the detector has not reported names a finding that is not there.
    let absent = "z".repeat(36);
    let (code, message) = logs
        .refusal(
            UPDATE_ANOMALY,
            &json!({
                "anomalyDetectorArn": detector,
                "anomalyId": absent,
                "suppressionType": "INFINITE",
            }),
        )
        .await;
    assert_eq!(
        code, NOT_FOUND,
        "case an anomalyId the detector has not reported: expected {NOT_FOUND}, got {code}"
    );
    assert_eq!(
        message,
        format!("No matching anomaly found for anomalyId: {absent}"),
        "case an anomalyId the detector has not reported: got {message:?}"
    );
}

/// The suppressions one detector holds are bounded: a suppression the clock has run out of is
/// dropped by the next write, and a write that would place one past the ceiling this emulator
/// keeps is refused rather than growing the store on request.
#[tokio::test]
async fn the_suppressions_one_detector_holds_are_bounded() {
    let logs = Logs::new();
    const GROUP: &str = "bounds/suppression-ceiling";
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;
    let (_, group_arn) = logs.group_arns(GROUP).await;
    let created = logs
        .ok(
            "CreateLogAnomalyDetector",
            &json!({"logGroupArnList": [group_arn]}),
        )
        .await;
    let detector = created["anomalyDetectorArn"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateLogAnomalyDetector answers an ARN, got {created}"))
        .to_string();

    // A `patternId` is `@length(32..32)`, so each id is that many characters.
    let pattern = |index: usize| format!("{index:032}");
    let suppress = |pattern: String, period: Option<Value>| {
        let mut body = Map::new();
        body.insert("anomalyDetectorArn".to_string(), json!(detector));
        body.insert("patternId".to_string(), json!(pattern));
        match period {
            Some(period) => {
                body.insert("suppressionType".to_string(), json!("LIMITED"));
                body.insert("suppressionPeriod".to_string(), period);
            }
            None => {
                body.insert("suppressionType".to_string(), json!("INFINITE"));
            }
        }
        Value::Object(body)
    };

    // The store holds exactly the suppressions placed, up to the ceiling.
    for index in 0..MAX_SUPPRESSIONS_PER_DETECTOR {
        logs.ok(UPDATE_ANOMALY, &suppress(pattern(index), None)).await;
    }
    assert_eq!(
        stored_suppressions(&logs, &detector),
        MAX_SUPPRESSIONS_PER_DETECTOR,
        "case the ceiling: expected the detector to hold every suppression placed"
    );

    // One past the ceiling is refused, and the store does not grow.
    let (code, message) = logs
        .refusal(UPDATE_ANOMALY, &suppress(pattern(MAX_SUPPRESSIONS_PER_DETECTOR), None))
        .await;
    assert_eq!(
        code, INVALID_PARAMETER,
        "case one past the ceiling: expected {INVALID_PARAMETER}, got {code} / {message}"
    );
    assert_eq!(
        message,
        too_many_suppressions_message(),
        "case one past the ceiling: got {message:?}"
    );
    assert_eq!(
        stored_suppressions(&logs, &detector),
        MAX_SUPPRESSIONS_PER_DETECTOR,
        "case one past the ceiling: a refused write stores nothing"
    );

    // A pattern the detector ALREADY holds a suppression for is still written at the ceiling:
    // the ceiling bounds how many it holds, not what a caller may change.
    logs.ok(UPDATE_ANOMALY, &suppress(pattern(0), None)).await;

    // Ending one frees a place, and the next write takes it.
    let mut ended = Map::new();
    ended.insert("anomalyDetectorArn".to_string(), json!(detector));
    ended.insert("patternId".to_string(), json!(pattern(0)));
    logs.ok(UPDATE_ANOMALY, &Value::Object(ended)).await;
    logs.ok(
        UPDATE_ANOMALY,
        &suppress(pattern(MAX_SUPPRESSIONS_PER_DETECTOR), None),
    )
    .await;
    assert_eq!(
        stored_suppressions(&logs, &detector),
        MAX_SUPPRESSIONS_PER_DETECTOR,
        "case after ending one: the store holds the ceiling again"
    );

    // A LIMITED suppression the clock has run out of is dropped by the next write: the count
    // goes back down once its period has passed, waited for as a CONDITION under a generous
    // deadline rather than for a span the test guessed. The pattern is one the detector
    // already holds a suppression for, so replacing it keeps the store at the ceiling.
    let brief = json!({"value": 1, "suppressionUnit": "SECONDS"});
    logs.ok(UPDATE_ANOMALY, &suppress(pattern(1), Some(brief)))
        .await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        // Every write materialises the expiries the clock owes, so this is the write a client
        // would make next.
        logs.ok(UPDATE_ANOMALY, &suppress(pattern(2), None)).await;
        let held = stored_suppressions(&logs, &detector);
        if held < MAX_SUPPRESSIONS_PER_DETECTOR {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case a suppression the clock ran out of: expected it dropped, {held} still held"
        );
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

/// How many suppressions the detector under `arn` holds in the shared store — the growth the
/// ceiling bounds, which no response reports.
fn stored_suppressions(logs: &Logs, arn: &str) -> usize {
    let state = logs
        .engine()
        .state::<ComAmazonawsCloudwatchlogsLogs20140328State>();
    let store = state.lock();
    store
        .anomaly_detectors
        .get(arn)
        .map_or(0, |detector| detector.suppressions.len())
}

/// The identifier bound belongs to the scheduled query's NAME: a query whose name sits at the
/// bound is reachable under its name AND under the ARN built from it, which is longer than the
/// bound, through every operation addressed by one — and a NAME past the bound is refused.
#[tokio::test]
async fn a_scheduled_query_is_addressed_by_the_name_bound_in_either_form() {
    let logs = Logs::new();

    // (case, the name the query is created under): both published bounds of the name, and one
    // between them.
    let names: [(&str, String); 3] = [
        ("the shortest name the member admits", "q".repeat(SHORTEST_NAME)),
        ("a name between the bounds", "q".repeat(LONGEST_NAME / 2)),
        ("the longest name the member admits", "q".repeat(LONGEST_NAME)),
    ];
    for (case, name) in &names {
        let created = logs.ok(CREATE_QUERY, &create_query(name, json!({}))).await;
        // The ARN is the identity the create minted for the query, which is what the other
        // form of the identifier is: it is accepted whatever the length of the name.
        let arn = created["scheduledQueryArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: a create answers scheduledQueryArn, got {created}"))
            .to_string();
        assert!(
            arn.starts_with(&format!("arn:aws:logs:{REGION}:")),
            "case {case}: the ARN names this service in the requesting Region, got {arn}"
        );

        // Every operation addressed by the identifier reaches the query under either form.
        for identifier in [name.clone(), arn.clone()] {
            let read = logs
                .ok(GET_QUERY, &json!({"identifier": identifier}))
                .await;
            assert_eq!(
                read["name"].as_str(),
                Some(name.as_str()),
                "case {case} by {identifier}: expected the query's own name, got {read}"
            );
            logs.ok(
                QUERY_HISTORY,
                &json!({"identifier": identifier, "startTime": 0, "endTime": now_ms()}),
            )
            .await;
            let mut update = create_query(name, json!({}));
            let body = update.as_object_mut().expect("the request is an object");
            body.remove("name");
            body.insert("identifier".to_string(), json!(identifier));
            logs.ok(UPDATE_QUERY, &update).await;
        }

        // The delete reaches it under the ARN too, and the read afterwards reports it gone.
        logs.ok(DELETE_QUERY, &json!({"identifier": arn})).await;
        let (code, message) = logs.refusal(GET_QUERY, &json!({"identifier": arn})).await;
        assert_eq!(
            code, NOT_FOUND,
            "case {case} after the delete: expected {NOT_FOUND}, got {code} / {message}"
        );
        assert_eq!(
            message,
            scheduled_query_not_found_message(&arn),
            "case {case} after the delete: got {message:?}"
        );
    }

    // A NAME past the bound is refused on the member, at the position this surface states it.
    let expected = clause(
        "scheduledQueryName",
        &format!("Member must have length less than or equal to {LONGEST_NAME}"),
    );
    let past = "q".repeat(LONGEST_NAME + 1);
    for (operation, body) in [
        (GET_QUERY, json!({"identifier": past})),
        (DELETE_QUERY, json!({"identifier": past})),
        (
            QUERY_HISTORY,
            json!({"identifier": past, "startTime": 0, "endTime": now_ms()}),
        ),
    ] {
        let (code, message) = logs.refusal(operation, &body).await;
        assert_eq!(
            code, VALIDATION,
            "case a name past the bound on {operation}: expected {VALIDATION}, got {code}"
        );
        assert_eq!(
            message, expected,
            "case a name past the bound on {operation}: expected {expected:?}, got {message:?}"
        );
    }
}

/// A map's KEYS are held to the key shape's own constraints by the operation carrying the map:
/// a key at the bound is stored, and one past it — or outside the key class — is refused with
/// that shape's whole set at the map member.
#[tokio::test]
async fn a_tag_key_outside_its_shape_is_refused_at_the_map_member() {
    let logs = Logs::new();
    const GROUP: &str = "bounds/tagged";
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;
    let (_, group_arn) = logs.group_arns(GROUP).await;

    let lookup_table = |key: &str| {
        json!({
            "destinationConfiguration": {
                "lookupTableConfiguration": {
                    "tableName": "bounds_table",
                    "roleArn": ROLE,
                    "tags": {key: "orders"},
                },
            },
        })
    };

    // A key AT the bound is taken, by the create that carries a tag map twice over: the query's
    // own tags and the lookup table's.
    let at_bound = "k".repeat(LONGEST_TAG_KEY);
    logs.ok(
        CREATE_QUERY,
        &create_query("bounds-tag-key-at-the-bound", lookup_table(&at_bound)),
    )
    .await;
    logs.ok(
        TAG_RESOURCE,
        &json!({"resourceArn": group_arn, "tags": {at_bound.clone(): "orders"}}),
    )
    .await;
    let tags = logs
        .ok("ListTagsForResource", &json!({"resourceArn": group_arn}))
        .await;
    assert_eq!(
        tags["tags"].get(&at_bound).and_then(Value::as_str),
        Some("orders"),
        "case a key at the bound: expected the tag stored, got {tags}"
    );

    // (case, the key the request carries): one past the bound, an empty key, and keys carrying
    // a character the key class does not admit.
    let outside: [(&str, String); 4] = [
        ("one character past the bound", "k".repeat(LONGEST_TAG_KEY + 1)),
        ("an empty key", String::new()),
        ("a key carrying a bang", "team!".to_string()),
        ("a key carrying a tab", "team\there".to_string()),
    ];
    for (case, key) in outside {
        // On the nested tag map of a lookup-table destination.
        let (code, message) = logs
            .refusal(
                CREATE_QUERY,
                &create_query("bounds-tag-key-outside", lookup_table(&key)),
            )
            .await;
        assert_eq!(
            code, VALIDATION,
            "case {case} on {CREATE_QUERY}: expected {VALIDATION}, got {code} / {message}"
        );
        let expected = tag_key_clause("destinationConfiguration.lookupTableConfiguration.tags");
        assert_eq!(
            message, expected,
            "case {case} on {CREATE_QUERY}: expected {expected:?}, got {message:?}"
        );

        // And on the tag map of the generic tagging surface, which words its refusal with its
        // own code.
        let (code, message) = logs
            .refusal(
                TAG_RESOURCE,
                &json!({"resourceArn": group_arn, "tags": {key: "orders"}}),
            )
            .await;
        assert_eq!(
            code, INVALID_PARAMETER,
            "case {case} on {TAG_RESOURCE}: expected {INVALID_PARAMETER}, got {code} / {message}"
        );
        let expected = tag_key_clause("tags");
        assert_eq!(
            message, expected,
            "case {case} on {TAG_RESOURCE}: expected {expected:?}, got {message:?}"
        );
    }
}

/// A schedule start time names when a scheduled query begins running, so neither write takes one
/// further behind the call than the span the service states.
#[tokio::test]
async fn a_schedule_start_time_behind_the_call_is_refused() {
    let logs = Logs::new();
    let expected = format!(
        "1 validation errors detected: ScheduleStartTime cannot be earlier than {} minutes ago",
        SCHEDULE_START_TIME_GRACE_MS / (60 * 1_000)
    );

    // (case, how far from the instant of the call the start time sits, whether it is taken)
    let rows: [(&str, i64, bool); 5] = [
        ("an hour ahead of the call", 60 * 60 * 1_000, true),
        ("the instant of the call", 0, true),
        ("inside the span the service takes", -SCHEDULE_START_TIME_GRACE_MS / 2, true),
        (
            "one second past that span",
            -SCHEDULE_START_TIME_GRACE_MS - 1_000,
            false,
        ),
        ("a day behind the call", -24 * 60 * 60 * 1_000, false),
    ];
    for (index, (case, offset_ms, taken)) in rows.into_iter().enumerate() {
        let name = format!("bounds-schedule-start-{index}");
        let start = json!({"scheduleStartTime": now_ms() + offset_ms});
        if taken {
            let created = logs.ok(CREATE_QUERY, &create_query(&name, start)).await;
            assert!(
                created["scheduledQueryArn"].as_str().is_some(),
                "case {case}: expected the query created, got {created}"
            );
            continue;
        }
        let (code, message) = logs
            .refusal(CREATE_QUERY, &create_query(&name, start.clone()))
            .await;
        assert_eq!(
            code, VALIDATION,
            "case {case} on {CREATE_QUERY}: expected {VALIDATION}, got {code} / {message}"
        );
        assert_eq!(
            message, expected,
            "case {case} on {CREATE_QUERY}: expected {expected:?}, got {message:?}"
        );
        // The query was never created, so the read reports nothing for that name either.
        let code = logs.err(GET_QUERY, &json!({"identifier": name})).await;
        assert_eq!(
            code, NOT_FOUND,
            "case {case}: a refused create stores nothing, expected {NOT_FOUND}, got {code}"
        );
    }

    // The update is held to the same bound, and the query keeps the window it had.
    let name = "bounds-schedule-start-update";
    logs.ok(CREATE_QUERY, &create_query(name, json!({}))).await;
    let mut update = create_query(name, json!({}));
    let body = update.as_object_mut().expect("the request is an object");
    body.remove("name");
    body.insert("identifier".to_string(), json!(name));
    body.insert(
        "scheduleStartTime".to_string(),
        json!(now_ms() - SCHEDULE_START_TIME_GRACE_MS - 1_000),
    );
    let (code, message) = logs.refusal(UPDATE_QUERY, &update).await;
    assert_eq!(
        code, VALIDATION,
        "case a start time past the span on {UPDATE_QUERY}: expected {VALIDATION}, got {code}"
    );
    assert_eq!(
        message, expected,
        "case a start time past the span on {UPDATE_QUERY}: expected {expected:?}, got \
         {message:?}"
    );
    let read = logs.ok(GET_QUERY, &json!({"identifier": name})).await;
    assert!(
        read.get("scheduleStartTime").is_none() || read["scheduleStartTime"].is_null(),
        "case a start time past the span: the refused update wrote nothing, got {read}"
    );
}
