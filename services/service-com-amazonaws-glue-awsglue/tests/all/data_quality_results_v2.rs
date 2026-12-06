// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the Glue PUBLISHED data quality result surface: what
//! `PublishDataQualityResultV2` records, and what `GetDataQualityResultV2`,
//! `BatchGetDataQualityResultV2` and `ListDataQualityResultsV2` report about it.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The rule under test: a publish RECORDS the result it was handed under a freshly minted
//! `ResultId` — the evaluation ran wherever the publisher ran it, so nothing of the answer is
//! computed here — and every read of that id serves back exactly the members the publish
//! carried, plus the instant it was published. An id no publish minted is the modelled
//! `EntityNotFoundException` for the single read and an entry of `ResultsNotFound` for the
//! batch, the listing reports what is stored newest published first and narrowed to the
//! criteria it is given, and a `ClientToken` stands for ONE publish: a repeat carrying it is
//! answered with the id the first publish minted, and the same token carrying a different
//! result is the modelled `IdempotentParameterMismatchException`.
//!
//! The recorded case — one publish and the reads of it — is ONE row of the tables below; the
//! rows differ along how many rules, analyzers, observations, dimensions, tags and descriptors
//! a publish carries, which score it reports (both published bounds included), whether it
//! states a ruleset, an execution window, statistics, telemetry, a run configuration or a
//! security configuration, and — for the refusals — how an id misses and which member of a
//! repeat differs.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{assert_echoed, call, emulator, error_code, error_message, ok, ACCOUNT_ID};

/// The fixed text every data quality RESULT id begins with, written out here rather than read
/// from the crate's own constant so this suite pins the grammar.
const RESULT_ID_PREFIX: &str = "dqresult-";

/// The members a publish carries that NO read of the result reports: the token the publish is
/// idempotent over, and the four members no V2 read surface declares.
///
/// Source: the output shapes of `GetDataQualityResultV2`, `BatchGetDataQualityResultV2` and
/// `ListDataQualityResultsV2` (`smithy_query operation=...`), none of which binds `Statistics`,
/// `RunConfiguration`, `Telemetry`, `DataQualitySecurityConfiguration` or `ClientToken`, where
/// the publish's request shape binds all five.
const NOT_REPORTED_BY_A_READ: [&str; 5] = [
    "ClientToken",
    "Statistics",
    "RunConfiguration",
    "Telemetry",
    "DataQualitySecurityConfiguration",
];

/// Source: the modelled `DataQualityEngine` enum (`smithy_query shape="DataQualityEngine"`),
/// whose published values are `PYTHON` and `SPARK`.
const TELEMETRY_ENGINE: &str = "SPARK";

/// The members of `request` a read of the published result must report back, which is every
/// member of the publish apart from [`NOT_REPORTED_BY_A_READ`].
fn reported_members(request: &Value) -> Value {
    let mut reported = request.clone();
    let members = reported
        .as_object_mut()
        .unwrap_or_else(|| panic!("a publish request is an object, got {request}"));
    for member in NOT_REPORTED_BY_A_READ {
        members.remove(member);
    }
    Value::Object(members.clone())
}

/// The same document with every NUMBER rendered as the double it is.
///
/// A comparison of two documents here is about the VALUES they carry: awsJson carries a double
/// whether its value is whole or not, and a JSON parser reads `3` and `3.0` as different kinds
/// of number, so both sides are brought onto one rendering before they are compared.
fn numbers_as_doubles(value: &Value) -> Value {
    match value {
        Value::Number(number) => json!(number.as_f64().unwrap_or_default().to_string()),
        Value::Object(members) => Value::Object(
            members
                .iter()
                .map(|(member, value)| (member.clone(), numbers_as_doubles(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(numbers_as_doubles).collect()),
        other => other.clone(),
    }
}

/// How many publishes this suite has made: the source of the `ClientToken`
/// [`with_client_token`] fills in, so two publishes of one test are never read as each
/// other's retry.
static PUBLISHES: AtomicU64 = AtomicU64::new(0);

/// `request` with the `ClientToken` the service requires of a publish filled in — a fresh one
/// per call, as an SDK fills an `@idempotencyToken` member — unless the request states one of
/// its own, which the rows about what a token stands for do.
fn with_client_token(request: &Value) -> Value {
    let mut body = request.clone();
    if body.get("ClientToken").is_none() {
        let minted = PUBLISHES.fetch_add(1, Ordering::Relaxed);
        body["ClientToken"] = json!(format!("suite-token-{minted}"));
    }
    body
}

/// Publish one result and answer the `ResultId` it minted.
async fn publish(router: &MultiServiceRouter, request: &Value) -> String {
    let published = ok(
        router,
        "PublishDataQualityResultV2",
        &with_client_token(request),
    )
    .await;
    published
        .get("ResultId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("the publish must answer a ResultId, got {published}"))
        .to_string()
}

/// What `GetDataQualityResultV2` reports for one published result.
async fn get_published(router: &MultiServiceRouter, result_id: &str) -> Value {
    ok(
        router,
        "GetDataQualityResultV2",
        &json!({ "ResultId": result_id }),
    )
    .await
}

/// What `BatchGetDataQualityResultV2` reports for a batch of ids.
async fn batch_get_published(router: &MultiServiceRouter, result_ids: &[&str]) -> Value {
    ok(
        router,
        "BatchGetDataQualityResultV2",
        &json!({ "ResultIds": result_ids }),
    )
    .await
}

/// The `ResultId`s a listing reports, in the order it reported them.
fn listed_ids(page: &Value) -> Vec<String> {
    page.get("Results")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("a listing must report Results, got {page}"))
        .iter()
        .map(|result| {
            result
                .get("ResultId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("every listed result carries a ResultId, got {result}"))
                .to_string()
        })
        .collect()
}

/// The smallest publish the model admits, under the evaluation context `context`: the two
/// `@required` maps and scalars and nothing else.
fn smallest_publish(context: &str) -> Value {
    json!({
        "Dimensions": { "cluster": "cluster-1" },
        "EvaluationContext": context,
        "Score": 0.5,
        "RuleResults": [],
    })
}

/// Whole seconds since the epoch, `offset` seconds from now — for an instant a filter bounds a
/// window by. The offsets the tests use are an hour wide, so nothing here depends on how fast
/// the host runs.
fn epoch_seconds(offset: i64) -> i64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    i64::try_from(now).unwrap_or(i64::MAX).saturating_add(offset)
}

/// Every member a publish carries is recorded and reported back by each of the three reads, and
/// the members no read declares are reported by none of them.
#[tokio::test]
async fn every_member_a_publish_carries_is_reported_by_every_read() {
    let router = emulator();

    // The rows differ along how much the publish carries: the smallest request the model
    // admits, the per-rule answers with their metrics and labels, the analyzer and observation
    // lists, the published bounds on the dimension, tag and descriptor maps, both bounds of
    // `Score`, and the members no read reports.
    let cases: Vec<(&str, Value)> = vec![
        (
            "the smallest publish the model admits",
            smallest_publish("ctx-smallest"),
        ),
        (
            "three rule results with their metrics, labels and messages",
            json!({
                "Dimensions": { "cluster": "cluster-2", "application": "app-7" },
                "EvaluationContext": "ctx-rules",
                "RulesetName": "orders-ruleset",
                "Score": 0.6666666666666666,
                "RuleResults": [
                    {
                        "Name": "Rule_1",
                        "Description": "RowCount > 0",
                        "Result": "PASS",
                        "EvaluatedMetrics": { "Dataset.*.RowCount": 20.0 },
                    },
                    {
                        "Name": "Rule_2",
                        "Description": "IsComplete \"note\"",
                        "Result": "FAIL",
                        "EvaluationMessage": "Value: 0.5 does not meet the constraint requirement",
                        "EvaluatedMetrics": { "Column.note.Completeness": 0.5 },
                        "EvaluatedRule": "IsComplete \"note\"",
                        "RuleMetrics": { "Column.note.Completeness": 0.5 },
                        "Labels": { "severity": "high" },
                    },
                    {
                        "Name": "Rule_3",
                        "Description": "IsUnique \"id\"",
                        "Result": "PASS",
                        "EvaluatedMetrics": { "Column.id.Uniqueness": 1.0 },
                    },
                ],
                "AggregatedMetrics": {
                    "TotalRowsProcessed": 20.0,
                    "TotalRowsPassed": 10.0,
                    "TotalRowsFailed": 10.0,
                    "TotalRulesProcessed": 3.0,
                    "TotalRulesPassed": 2.0,
                    "TotalRulesFailed": 1.0,
                },
            }),
        ),
        (
            "a perfect score with analyzer results and an observation",
            json!({
                "Dimensions": { "workgroup": "wg-1" },
                "EvaluationContext": "ctx-analyzers",
                "Score": 1.0,
                "RuleResults": [{ "Name": "Rule_1", "Result": "PASS" }],
                "AnalyzerResults": [{
                    "Name": "RowCount",
                    "Description": "RowCount of the dataset",
                    "EvaluationMessage": "the analyzer measured the dataset",
                    "EvaluatedMetrics": { "Dataset.*.RowCount": 12.0 },
                    "EvaluatedDistributions": {
                        "Column.status.Distribution": {
                            "BinEdges": ["ACTIVE", "INACTIVE"],
                            "Count": [8, 4],
                            "DataType": "STRING",
                        },
                    },
                }],
                "Observations": [{
                    "Description": "the row count is outside the predicted range",
                    "MetricBasedObservation": {
                        "MetricName": "Dataset.*.RowCount",
                        "StatisticId": "st-0123456789abcdef",
                        "MetricValues": {
                            "ActualValue": 12.0,
                            "ExpectedValue": 20.0,
                            "LowerLimit": 18.0,
                            "UpperLimit": 22.0,
                        },
                        "NewRules": ["RowCount between 18 and 22"],
                    },
                }],
            }),
        ),
        (
            "a zero score at every published map bound",
            json!({
                "Dimensions": {
                    "d1": "1", "d2": "2", "d3": "3", "d4": "4", "d5": "5",
                    "d6": "6", "d7": "7", "d8": "8", "d9": "9", "d10": "10",
                },
                "Tags": { "t1": "1", "t2": "2", "t3": "3", "t4": "4", "t5": "5" },
                "Descriptors": {
                    "p1": "1", "p2": "2", "p3": "3", "p4": "4", "p5": "5",
                    "p6": "6", "p7": "7", "p8": "8", "p9": "9", "p10": "10",
                },
                "EvaluationContext": "ctx-bounds",
                "Score": 0.0,
                "RuleResults": [{ "Name": "Rule_1", "Result": "FAIL" }],
            }),
        ),
        (
            "an execution window and the members no read reports",
            json!({
                "Dimensions": { "project": "project-9" },
                "Tags": { "team": "data-platform" },
                "Descriptors": { "environment": "staging" },
                "EvaluationContext": "ctx-window",
                "RulesetName": "staging-ruleset",
                "Score": 0.25,
                "RuleResults": [
                    { "Name": "Rule_1", "Result": "PASS" },
                    { "Name": "Rule_2", "Result": "FAIL" },
                    { "Name": "Rule_3", "Result": "FAIL" },
                    { "Name": "Rule_4", "Result": "FAIL" },
                ],
                "ExecutionStartedOn": 1_735_689_600,
                "ExecutionCompletedOn": 1_735_689_900,
                "ClientToken": "token-window-case",
                "DataQualitySecurityConfiguration": "dq-security-configuration",
                "RunConfiguration": { "ObservationsEnabled": "ALL", "ObservationMode": "FIXED" },
                "Telemetry": {
                    "VcpuHours": 0.5,
                    "FlagsEnabled": { "row-level": "true", "profiling": "false" },
                    "LibraryVersion": "1.2.3",
                    "SparkVersion": "3.5",
                    "HostRuntimeVersion": "4.0",
                    "Engine": TELEMETRY_ENGINE,
                },
                "Statistics": [{
                    "StatisticId": "st-00000000000000001",
                    "ProfileId": "dqprofile-00000000000000001",
                    "StatisticName": "RowCount",
                    "DoubleValue": 20.0,
                    "EvaluationLevel": "Dataset",
                    "ColumnsReferenced": ["id"],
                    "RecordedOn": 1_735_689_900,
                }],
            }),
        ),
    ];

    let mut minted: Vec<String> = Vec::new();
    // The row that names a security configuration names one this account HOLDS: the publish
    // resolves that name.
    ok(
        &router,
        "CreateSecurityConfiguration",
        &json!({
            "Name": "dq-security-configuration",
            "EncryptionConfiguration": { "S3Encryption": [{ "S3EncryptionMode": "SSE-S3" }] },
        }),
    )
    .await;
    for (case, request) in &cases {
        let result_id = publish(&router, request).await;
        assert!(
            !minted.contains(&result_id),
            "case {case:?}: every publish mints its own ResultId, got {result_id} again"
        );
        minted.push(result_id.clone());

        let expected = reported_members(request);
        let read = get_published(&router, &result_id).await;
        assert_eq!(
            read.get("ResultId").and_then(Value::as_str),
            Some(result_id.as_str()),
            "case {case:?}: the read is addressed by the id the publish minted, got {read}"
        );
        assert_echoed(
            case,
            &numbers_as_doubles(&expected),
            &numbers_as_doubles(&read),
        );
        assert!(
            read.get("ResultPublishedOn")
                .and_then(Value::as_f64)
                .is_some(),
            "case {case:?}: the read reports when the result was published, got {read}"
        );
        for member in NOT_REPORTED_BY_A_READ {
            assert!(
                read.get(member).is_none(),
                "case {case:?}: no read declares {member}, got {read}"
            );
        }

        let batch = batch_get_published(&router, &[&result_id]).await;
        let items = batch
            .get("Results")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: the batch must report Results, got {batch}"));
        assert_eq!(
            items.len(),
            1,
            "case {case:?}: one requested id answers one result, got {batch}"
        );
        assert_echoed(
            case,
            &numbers_as_doubles(&expected),
            &numbers_as_doubles(&items[0]),
        );
        assert!(
            batch.get("ResultsNotFound").is_none(),
            "case {case:?}: a batch that resolved every id reports no misses, got {batch}"
        );
    }

    // The listing's own projection of each of them, read off the same stored records.
    let listed = ok(&router, "ListDataQualityResultsV2", &json!({})).await;
    for ((case, request), result_id) in cases.iter().zip(minted.iter()) {
        let described = listed
            .get("Results")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: the listing must report Results"))
            .iter()
            .find(|result| result.get("ResultId").and_then(Value::as_str) == Some(result_id))
            .unwrap_or_else(|| panic!("case {case:?}: the listing must report {result_id}"));
        for member in ["Dimensions", "EvaluationContext", "Descriptors"] {
            if let Some(sent) = request.get(member) {
                assert_echoed(case, sent, &described[member]);
            }
        }
        assert!(
            described
                .get("ResultPublishedOn")
                .and_then(Value::as_f64)
                .is_some(),
            "case {case:?}: the listing reports when the result was published, got {described}"
        );
    }
}

/// An id no publish of this account minted is the modelled miss for the single read; for the
/// batch it is an entry of `ResultsNotFound` where it carries the grammar a result id carries
/// and a refusal of the whole batch where it does not — never an empty answer — and reading
/// changes nothing.
#[tokio::test]
async fn an_id_no_publish_minted_is_refused_by_every_read() {
    let router = emulator();
    let known = publish(&router, &smallest_publish("ctx-miss")).await;

    // The rows differ along HOW the id misses: never minted, a prefix of a minted one, a minted
    // one with one more character, a minted one recased, and the shortest and longest
    // `HashString` the model admits (`length 1..255`).
    let cases: Vec<(&str, String)> = vec![
        ("an id nothing minted", "no-such-result-id".to_string()),
        ("a prefix of a minted id", known[..known.len() - 1].to_string()),
        ("a minted id with one more character", format!("{known}0")),
        ("a minted id recased", known.to_uppercase()),
        ("the shortest id the model admits", "a".to_string()),
        ("the longest id the model admits", "z".repeat(255)),
    ];

    for (case, result_id) in &cases {
        assert_ne!(
            result_id, &known,
            "case {case:?}: the row must name an id no publish minted"
        );
        let (status, parsed) = call(
            &router,
            "GetDataQualityResultV2",
            &json!({ "ResultId": result_id }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: an id no publish minted is refused, got {status} with {parsed}"
        );
        assert!(
            error_code(&parsed).ends_with("EntityNotFoundException"),
            "case {case:?}: expected EntityNotFoundException, got {}",
            error_code(&parsed)
        );
        assert_eq!(
            error_message(&parsed),
            format!(
                "Cannot find Data Quality Result in account {ACCOUNT_ID} with id {result_id}"
            ),
            "case {case:?}: the miss names the class, the account and the id the request sent"
        );
    }

    // The batch reports the misses BESIDE the results it resolved, one answer per requested id,
    // in the request's own order — for the ids that carry a result id's grammar, which are the
    // ids a result could have been published under.
    let missing_inside_the_grammar: Vec<&str> = cases
        .iter()
        .map(|(_, id)| id.as_str())
        .filter(|id| id.starts_with(RESULT_ID_PREFIX))
        .collect();
    assert!(
        missing_inside_the_grammar.len() >= 2,
        "the rows must cover more than one way an id inside the grammar misses, got \
         {missing_inside_the_grammar:?}"
    );
    let requested: Vec<&str> = std::iter::once(known.as_str())
        .chain(missing_inside_the_grammar.iter().copied())
        .collect();
    let batch = batch_get_published(&router, &requested).await;
    assert_eq!(
        listed_ids(&json!({ "Results": batch["Results"] })),
        vec![known.clone()],
        "the batch resolves only the id a publish minted, got {batch}"
    );
    assert_eq!(
        batch
            .get("ResultsNotFound")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("the batch must report the ids that missed, got {batch}"))
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<&str>>(),
        missing_inside_the_grammar,
        "every missing id is reported once, in the order the request listed them, got {batch}"
    );

    // A batch of nothing but misses resolves no result at all, rather than failing.
    let all_missing = batch_get_published(&router, &[missing_inside_the_grammar[0]]).await;
    assert_eq!(
        all_missing["Results"],
        json!([]),
        "a batch that resolved nothing reports an empty list, got {all_missing}"
    );

    // A malformed id is a bad REQUEST and not a miss: the pattern `HashString` declares admits
    // no control character other than a tab, and the batch holds every element to the grammar a
    // result id carries, so one element outside it refuses the whole batch.
    let outside_the_grammar: Vec<&str> = cases
        .iter()
        .map(|(_, id)| id.as_str())
        .filter(|id| !id.starts_with(RESULT_ID_PREFIX))
        .collect();
    let mut malformed: Vec<(String, &str, Value)> = vec![
        (
            "the single read, an id outside the member's pattern".to_string(),
            "GetDataQualityResultV2",
            json!({ "ResultId": "with\na-newline" }),
        ),
        (
            "the batch read, an id outside the member's pattern".to_string(),
            "BatchGetDataQualityResultV2",
            json!({ "ResultIds": ["with\na-newline"] }),
        ),
        (
            "the batch read, one element outside the grammar beside a minted id".to_string(),
            "BatchGetDataQualityResultV2",
            json!({ "ResultIds": [known.clone(), "no-such-result-id"] }),
        ),
    ];
    malformed.extend(outside_the_grammar.iter().map(|id| {
        (
            format!("the batch read, {id:?}"),
            "BatchGetDataQualityResultV2",
            json!({ "ResultIds": [id] }),
        )
    }));

    for (case, operation, body) in &malformed {
        let (status, parsed) = call(&router, operation, body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a malformed id is refused, got {status} with {parsed}"
        );
        assert!(
            error_code(&parsed).ends_with("InvalidInputException"),
            "case {case:?}: expected InvalidInputException, got {}",
            error_code(&parsed)
        );
    }

    // None of those refusals touched the result that IS there.
    let read = get_published(&router, &known).await;
    assert_eq!(
        read.get("ResultId").and_then(Value::as_str),
        Some(known.as_str()),
        "the published result is still readable after every refused read, got {read}"
    );
}

/// The listing reports what is stored newest published first, pages over it, and reports only
/// the results every member of the criteria admits.
#[tokio::test]
async fn the_listing_pages_over_published_results_and_narrows_to_its_criteria() {
    let router = emulator();

    // (the evaluation context, the dimensions) — the rows differ along the context and along
    // which dimensions identify where the evaluation ran.
    let published: [(&str, Value); 4] = [
        ("ctx-a", json!({ "cluster": "cluster-1", "stage": "dev" })),
        ("ctx-b", json!({ "cluster": "cluster-1", "stage": "prod" })),
        ("ctx-b", json!({ "cluster": "cluster-2", "stage": "prod" })),
        ("ctx-c", json!({ "cluster": "cluster-2" })),
    ];
    let mut minted: Vec<String> = Vec::new();
    for (context, dimensions) in &published {
        let mut request = smallest_publish(context);
        request["Dimensions"] = dimensions.clone();
        minted.push(publish(&router, &request).await);
    }
    // Newest published first, which is the publish order reversed.
    let newest_first: Vec<String> = minted.iter().rev().cloned().collect();

    let all = ok(&router, "ListDataQualityResultsV2", &json!({})).await;
    assert_eq!(
        listed_ids(&all),
        newest_first,
        "an unfiltered listing reports every published result, newest first, got {all}"
    );
    assert!(
        all.get("NextToken").is_none(),
        "a listing that reached the end of the store names no next page, got {all}"
    );

    // Paging: two at a time walks the same order exactly once.
    let mut walked: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    for page_number in 0..10 {
        let mut body = json!({ "MaxResults": 2 });
        if let Some(cursor) = token.as_deref() {
            body["NextToken"] = json!(cursor);
        }
        let page = ok(&router, "ListDataQualityResultsV2", &body).await;
        let ids = listed_ids(&page);
        assert!(
            ids.len() <= 2,
            "page {page_number}: a page holds at most MaxResults results, got {page}"
        );
        walked.extend(ids);
        token = page
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if token.is_none() {
            break;
        }
    }
    assert_eq!(
        walked, newest_first,
        "paging walks the whole listing in its own order, once each, got {walked:?}"
    );

    // (case, the criteria, the ids they admit)
    let filters: Vec<(&str, Value, Vec<String>)> = vec![
        (
            "one evaluation context",
            json!({ "EvaluationContext": "ctx-b" }),
            vec![minted[2].clone(), minted[1].clone()],
        ),
        (
            "an evaluation context nothing published",
            json!({ "EvaluationContext": "ctx-none" }),
            Vec::new(),
        ),
        (
            "one dimension every publish of a cluster carries",
            json!({ "Dimensions": { "cluster": "cluster-2" } }),
            vec![minted[3].clone(), minted[2].clone()],
        ),
        (
            "two dimensions, which one publish carries both of",
            json!({ "Dimensions": { "cluster": "cluster-1", "stage": "prod" } }),
            vec![minted[1].clone()],
        ),
        (
            "a dimension with a value nothing published",
            json!({ "Dimensions": { "cluster": "cluster-9" } }),
            Vec::new(),
        ),
        (
            "a dimension and a context that no one result satisfies together",
            json!({ "EvaluationContext": "ctx-a", "Dimensions": { "stage": "prod" } }),
            Vec::new(),
        ),
        (
            "a window every published result sits inside",
            json!({ "PublishedAfter": epoch_seconds(-3_600), "PublishedBefore": epoch_seconds(3_600) }),
            newest_first.clone(),
        ),
        (
            "a window that opens after every published result",
            json!({ "PublishedAfter": epoch_seconds(3_600) }),
            Vec::new(),
        ),
        (
            "a window that closes before every published result",
            json!({ "PublishedBefore": epoch_seconds(-3_600) }),
            Vec::new(),
        ),
        (
            "a data source, which no published result is associated with",
            json!({ "DataSource": { "GlueTable": { "DatabaseName": "db", "TableName": "t" } } }),
            Vec::new(),
        ),
    ];

    for (case, filter, expected) in &filters {
        let page = ok(
            &router,
            "ListDataQualityResultsV2",
            &json!({ "Filter": filter }),
        )
        .await;
        assert_eq!(
            &listed_ids(&page),
            expected,
            "case {case:?}: the criteria admit exactly those results, got {page}"
        );
    }

    // A `DataSource` that addresses neither kind of table is bad input: the criteria document
    // `DatabaseName` and `TableName` as required of it.
    let (status, parsed) = call(
        &router,
        "ListDataQualityResultsV2",
        &json!({ "Filter": { "DataSource": {} } }),
    )
    .await;
    assert_eq!(
        status, 400,
        "a data source addressing no table is refused, got {status} with {parsed}"
    );
    assert!(
        error_code(&parsed).ends_with("InvalidInputException"),
        "expected InvalidInputException, got {}",
        error_code(&parsed)
    );
}

/// A `ClientToken` stands for ONE publish: a repeat carrying it is answered with the id that
/// publish minted and records nothing, and the same token carrying a DIFFERENT result is
/// refused.
#[tokio::test]
async fn a_client_token_stands_for_one_publish() {
    let router = emulator();

    /// The token every publish of this test carries.
    const TOKEN: &str = "token-publish-once";

    let request = json!({
        "Dimensions": { "cluster": "cluster-1", "application": "app-1", "stage": "prod" },
        "Tags": { "team": "data", "owner": "dq" },
        "Descriptors": { "database": "sales", "table": "orders" },
        "EvaluationContext": "ctx-idempotent",
        "RulesetName": "orders-ruleset",
        "Score": 0.75,
        "RuleResults": [
            { "Name": "Rule_1", "Result": "PASS", "EvaluatedMetrics": { "Dataset.*.RowCount": 4.0 } },
            { "Name": "Rule_2", "Result": "FAIL", "Labels": { "severity": "low", "owner": "dq" } },
        ],
        "Statistics": [{ "StatisticName": "RowCount", "DoubleValue": 4.0 }],
        "Telemetry": { "FlagsEnabled": { "a": "1", "b": "2" }, "LibraryVersion": "1.0" },
        "ClientToken": TOKEN,
    });

    let first = publish(&router, &request).await;
    // A repeat of the SAME publish is that publish's retry: the same id, and still one result.
    for attempt in 0..3 {
        let again = publish(&router, &request).await;
        assert_eq!(
            again, first,
            "retry {attempt}: a repeat under one token is answered with the id the publish \
             minted, got {again}"
        );
    }
    let listed = ok(&router, "ListDataQualityResultsV2", &json!({})).await;
    assert_eq!(
        listed_ids(&listed),
        vec![first.clone()],
        "the retries recorded no second result, got {listed}"
    );

    // (case, the member that differs, its other value) — the rows differ along WHICH member of
    // the publish the second request changed, the three the reads do not report included.
    let mutations: Vec<(&str, &str, Value)> = vec![
        ("the score", "Score", json!(0.5)),
        (
            "a dimension's value",
            "Dimensions",
            json!({ "cluster": "cluster-2", "application": "app-1", "stage": "prod" }),
        ),
        (
            "one dimension more",
            "Dimensions",
            json!({
                "cluster": "cluster-1", "application": "app-1", "stage": "prod",
                "region": "us-east-1",
            }),
        ),
        ("the evaluation context", "EvaluationContext", json!("ctx-other")),
        ("the ruleset name", "RulesetName", json!("other-ruleset")),
        ("a tag", "Tags", json!({ "team": "other", "owner": "dq" })),
        (
            "a descriptor",
            "Descriptors",
            json!({ "database": "sales", "table": "returns" }),
        ),
        (
            "one rule result more",
            "RuleResults",
            json!([
                { "Name": "Rule_1", "Result": "PASS", "EvaluatedMetrics": { "Dataset.*.RowCount": 4.0 } },
                { "Name": "Rule_2", "Result": "FAIL", "Labels": { "severity": "low", "owner": "dq" } },
                { "Name": "Rule_3", "Result": "PASS" },
            ]),
        ),
        (
            "a metric inside one rule result",
            "RuleResults",
            json!([
                { "Name": "Rule_1", "Result": "PASS", "EvaluatedMetrics": { "Dataset.*.RowCount": 8.0 } },
                { "Name": "Rule_2", "Result": "FAIL", "Labels": { "severity": "low", "owner": "dq" } },
            ]),
        ),
        (
            "a statistic, which no read reports",
            "Statistics",
            json!([{ "StatisticName": "RowCount", "DoubleValue": 8.0 }]),
        ),
        (
            "a telemetry flag, which no read reports",
            "Telemetry",
            json!({ "FlagsEnabled": { "a": "9", "b": "2" }, "LibraryVersion": "1.0" }),
        ),
        (
            "the execution window, which the first publish did not state",
            "ExecutionStartedOn",
            json!(1_735_689_600),
        ),
    ];

    for (case, member, value) in &mutations {
        let mut different = request.clone();
        different[*member] = value.clone();
        let (status, parsed) = call(&router, "PublishDataQualityResultV2", &different).await;
        assert_eq!(
            status, 400,
            "case {case:?}: one token cannot stand for two results, got {status} with {parsed}"
        );
        assert!(
            error_code(&parsed).ends_with("IdempotentParameterMismatchException"),
            "case {case:?}: expected IdempotentParameterMismatchException, got {}",
            error_code(&parsed)
        );
        assert_eq!(
            error_message(&parsed),
            "ClientToken was reused with a different request body",
            "case {case:?}: the refusal names the member that stands for one publish and \
             discloses nothing of either request"
        );
    }

    // The same result under ANOTHER token is a second publish, which mints its own id.
    let mut second_token = request.clone();
    second_token["ClientToken"] = json!("token-publish-twice");
    let second = publish(&router, &second_token).await;
    assert_ne!(
        second, first,
        "a publish under another token mints its own id, got {second}"
    );
    let listed = ok(&router, "ListDataQualityResultsV2", &json!({})).await;
    assert_eq!(
        listed_ids(&listed),
        vec![second.clone(), first.clone()],
        "the store holds one result per publish, newest first, got {listed}"
    );
    // Both are readable, each under its own id.
    for (case, result_id) in [("the first publish", &first), ("the second", &second)] {
        let read = get_published(&router, result_id).await;
        assert_eq!(
            read.get("ResultId").and_then(Value::as_str),
            Some(result_id.as_str()),
            "case {case:?}: the result is readable under the id it was minted with, got {read}"
        );
    }
}
