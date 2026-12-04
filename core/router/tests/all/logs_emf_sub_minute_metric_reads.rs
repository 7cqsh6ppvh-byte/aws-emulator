// SPDX-License-Identifier: CC0-1.0

//! A metric extracted from Embedded Metric Format log events is readable at a SUB-MINUTE
//! `Period`, in the buckets the resolution its directive declared stores it at.
//!
//! The rule under test: **the `StorageResolution` an extracted metric declares decides the
//! granularity CloudWatch stores its observations at — "Setting this to 1 specifies this metric as
//! a high-resolution metric, so that CloudWatch stores the metric with sub-minute resolution down
//! to one second. Setting this to 60 specifies this metric as regular resolution, which CloudWatch
//! stores at 1-minute resolution" (`smithy_query(query="doc",shape="MetricDatum",
//! member="StorageResolution")`), the default being 60 ("This field is optional, if you do not
//! specify it the default of 60 is used") — and NOT whether a read retrieves them: a
//! `GetMetricStatistics` read at a period FINER than that granularity still answers with every
//! observation in range, each reported in the window its own STORED instant falls in. So a
//! regular-resolution series read at any sub-minute period answers with one datapoint per whole
//! minute, stamped on the minute boundary its observations were truncated to and aggregating all
//! of them, while a high-resolution series answers with the sub-minute buckets it does hold.**
//!
//! Two crates have to agree for that to hold — CloudWatch Logs extracts and publishes the
//! declaration, CloudWatch stores and windows it — so the suite lives here: a crate-local test
//! sees only one side of it.
//!
//! The rows differ along what the rule generalises over: the resolution the directive declares
//! (`StorageResolution` 1, `StorageResolution` 60 and the omitted member), the period the read
//! asks for (every sub-minute value `GetMetricStatisticsInput$Period` enumerates — "the period can
//! be 1, 5, 10, 20, 30, 60, or any multiple of 60" — plus the minute itself, which is where the
//! two resolutions must agree), how many documents the minute carries, where inside the minute
//! their instants fall (one second apart, spread across the minute, two in the SAME second) and
//! whether they carry equal or distinct values. The recorded twelve-document minute read at
//! `Period` 1 is a single row.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request here is signed for.
const REGION: &str = "us-east-1";

/// CloudWatch Logs' `X-Amz-Target` prefix and the signing name its credential scope carries.
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";
const LOGS_SIGNING_NAME: &str = "logs";

/// CloudWatch's `X-Amz-Target` prefix and signing name (`sigv4Name: monitoring`).
const CLOUDWATCH_TARGET_PREFIX: &str = "GraniteServiceVersion20100801";
const CLOUDWATCH_SIGNING_NAME: &str = "monitoring";

/// One minute, in seconds: the granularity a regular-resolution metric is stored at, and the span
/// every row's documents fall inside.
const MINUTE: i64 = 60;

/// Every `Period` a read here asks for: the five sub-minute granularities
/// `GetMetricStatisticsInput$Period` enumerates ("the period can be 1, 5, 10, 20, 30, 60, or any
/// multiple of 60") and the minute itself, where a regular-resolution series is stored and so
/// where both resolutions must report the same window.
const PERIODS: [i64; 6] = [1, 5, 10, 20, 30, MINUTE];

/// The statistics every read asks for.
const STATISTICS: [&str; 4] = ["SampleCount", "Sum", "Minimum", "Maximum"];

/// The `StandardUnit` value CloudWatch reports for observations whose publisher declared no unit,
/// as the model's `StandardUnit` enumeration spells it.
const UNIT_NONE: &str = "None";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// The SigV4 header a request carries, naming the signing name the router routes on.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host;x-amz-target, Signature=0123456789abcdef"
    )
}

/// Call one operation of either service over its awsJson wire, requiring HTTP 200.
async fn call(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    target_prefix: &str,
    content_type: &str,
    operation: &str,
    request: &Value,
) -> Value {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", content_type)
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(
            serde_json::to_vec(request).expect("the request serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {operation}, got {status} with body {parsed}"
    );
    parsed
}

/// Call one CloudWatch Logs operation.
async fn logs(router: &MultiServiceRouter, case: &str, operation: &str, request: &Value) -> Value {
    call(
        router,
        case,
        LOGS_SIGNING_NAME,
        LOGS_TARGET_PREFIX,
        "application/x-amz-json-1.1",
        operation,
        request,
    )
    .await
}

/// Call one CloudWatch operation.
async fn cloudwatch(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: &Value,
) -> Value {
    call(
        router,
        case,
        CLOUDWATCH_SIGNING_NAME,
        CLOUDWATCH_TARGET_PREFIX,
        "application/x-amz-json-1.0",
        operation,
        request,
    )
    .await
}

/// Epoch seconds, the unit CloudWatch windows a series by.
fn now_secs() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_secs(),
    )
    .expect("the epoch seconds fit in an i64")
}

/// The whole minute a few minutes back that every row's documents fall inside: a boundary, so the
/// windows the reads lay are anchored on the same instant whatever the clock says, and inside the
/// three hours a sub-minute period is served from ("Data points with a period of less than 60
/// seconds are available for 3 hours", `GetMetricStatistics`).
fn settled_minute() -> i64 {
    let recent = now_secs() - 4 * MINUTE;
    recent - recent.rem_euclid(MINUTE)
}

/// A log group and a stream inside it, both created.
async fn group_with_stream(router: &MultiServiceRouter, case: &str, group: &str, stream: &str) {
    logs(router, case, "CreateLogGroup", &json!({"logGroupName": group})).await;
    logs(
        router,
        case,
        "CreateLogStream",
        &json!({"logGroupName": group, "logStreamName": stream}),
    )
    .await;
}

/// An Embedded Metric Format document: the `_aws` metadata the format defines, carrying
/// `directive`, plus the document's own members.
fn emf_document(timestamp_ms: i64, directive: &Value, members: &[(&str, Value)]) -> String {
    let mut document = json!({
        "_aws": {
            "Timestamp": timestamp_ms,
            "CloudWatchMetrics": [directive],
        },
    });
    for (member, value) in members {
        document[*member] = value.clone();
    }
    document.to_string()
}

/// Ingest one batch of log events, each entry a `(timestamp, message)` pair, requiring the whole
/// batch to be accepted.
async fn ingest(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    stream: &str,
    events: &[(i64, String)],
) {
    let log_events: Vec<Value> = events
        .iter()
        .map(|(timestamp_ms, message)| json!({"timestamp": timestamp_ms, "message": message}))
        .collect();
    let response = logs(
        router,
        case,
        "PutLogEvents",
        &json!({
            "logGroupName": group,
            "logStreamName": stream,
            "logEvents": log_events,
        }),
    )
    .await;
    assert!(
        response.get("rejectedLogEventsInfo").is_none(),
        "case {case:?}: the batch must be accepted whole, got {response}"
    );
}

/// The `Dimensions` list a CloudWatch read names, from `(name, value)` pairs.
fn read_dimensions(pairs: &[(&str, &str)]) -> Value {
    Value::Array(
        pairs
            .iter()
            .map(|(name, value)| json!({"Name": name, "Value": value}))
            .collect(),
    )
}

/// One window a read must report: its instant as an OFFSET from the minute the documents fall in,
/// and the statistics over the observations it holds.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Window {
    /// Seconds from the start of that minute to the window's own `Timestamp`.
    at: i64,
    /// `SampleCount`: how many observations the window aggregated.
    sample_count: f64,
    /// `Sum`: their total.
    sum: f64,
    /// `Minimum`: the smallest of them.
    minimum: f64,
    /// `Maximum`: the largest of them.
    maximum: f64,
}

/// The windows the rule requires for documents stored at `span`-second granularity and read at
/// `period`-wide windows laid from a minute boundary.
///
/// Every observation is placed at the start of the span its own instant falls in (`span` 1 keeping
/// the second it was published at, `span` 60 truncating to the whole minute), and the window it is
/// reported in is the `period`-wide one that placed instant falls in. Every period here divides a
/// minute, so the grid a read lays from a minute boundary has a boundary at the documents' own
/// minute and the arithmetic stays inside it.
fn expected_windows(span: i64, period: i64, documents: &[(i64, f64)]) -> Vec<Window> {
    let mut folded: BTreeMap<i64, Vec<f64>> = BTreeMap::new();
    for (offset, value) in documents {
        let stored = offset - offset.rem_euclid(span);
        folded
            .entry(stored - stored.rem_euclid(period))
            .or_default()
            .push(*value);
    }
    folded
        .into_iter()
        .map(|(at, values)| Window {
            at,
            #[allow(clippy::cast_precision_loss)]
            sample_count: values.len() as f64,
            sum: values.iter().sum(),
            minimum: values.iter().copied().fold(f64::INFINITY, f64::min),
            maximum: values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        })
        .collect()
}

/// The windows CloudWatch reports for one series, read at `period` over the minute `minute` plus a
/// minute either side of it, oldest first.
async fn read_windows(
    router: &MultiServiceRouter,
    case: &str,
    namespace: &str,
    metric_name: &str,
    dimensions: &Value,
    minute: i64,
    period: i64,
) -> (Vec<Window>, Vec<String>) {
    let reply = cloudwatch(
        router,
        case,
        "GetMetricStatistics",
        &json!({
            "Namespace": namespace,
            "MetricName": metric_name,
            "Dimensions": dimensions,
            // "The value specified is inclusive" (`$StartTime`) against "The value specified is
            // exclusive" (`$EndTime`): a minute before the documents' own minute and a minute
            // after it, so a window that placed an observation outside that minute would show.
            "StartTime": (minute - MINUTE) as f64,
            "EndTime": (minute + 2 * MINUTE) as f64,
            "Period": period,
            "Statistics": STATISTICS,
        }),
    )
    .await;
    let points: Vec<Value> = reply["Datapoints"].as_array().cloned().unwrap_or_default();
    let mut windows: Vec<Window> = points
        .iter()
        .map(|point| {
            let number = |name: &str| point.get(name).and_then(Value::as_f64).unwrap_or_default();
            #[allow(clippy::cast_possible_truncation)]
            Window {
                at: number("Timestamp") as i64 - minute,
                sample_count: number("SampleCount"),
                sum: number("Sum"),
                minimum: number("Minimum"),
                maximum: number("Maximum"),
            }
        })
        .collect();
    windows.sort_by_key(|window| window.at);
    let units: Vec<String> = points
        .iter()
        .map(|point| point["Unit"].as_str().unwrap_or_default().to_string())
        .collect();
    (windows, units)
}

/// One row of the table: a metric whose directive declares a resolution, and the documents of one
/// minute that publish it.
struct Row {
    /// What this row varies, named in every assertion.
    case: &'static str,
    /// The metric the directive declares, which is also the document member holding its value.
    metric: &'static str,
    /// The `StorageResolution` the directive declares, or `None` for a directive that omits it.
    storage_resolution: Option<i64>,
    /// The granularity that declaration stores an observation at, in seconds — one second for a
    /// high-resolution metric, the whole minute for a regular-resolution one, which is also what
    /// an omitted member defaults to.
    stored_span: i64,
    /// The `Unit` the directive declares, when it declares one.
    unit: Option<&'static str>,
    /// The documents of the minute: each `(the second inside the minute its instant falls at, the
    /// value it declares)`.
    documents: Vec<(i64, f64)>,
}

/// Every declared resolution, read at every period a read may ask for, answers with the buckets
/// that resolution stores the minute's documents in.
#[tokio::test]
async fn a_sub_minute_read_reports_an_extracted_series_at_its_stored_granularity() {
    let router = build_router();
    let minute = settled_minute();

    let rows: Vec<Row> = vec![
        Row {
            // The recorded case: twelve documents counting one each, published with no
            // `StorageResolution` at all.
            case: "an omitted StorageResolution, twelve documents one second apart",
            metric: "OrderCount",
            storage_resolution: None,
            stored_span: MINUTE,
            unit: Some("Count"),
            documents: (0..12).map(|second| (second, 1.0)).collect(),
        },
        Row {
            case: "StorageResolution 60 declared, three documents spread across the minute",
            metric: "OrderBytes",
            storage_resolution: Some(60),
            stored_span: MINUTE,
            unit: Some("Bytes"),
            documents: vec![(0, 10.0), (29, 20.5), (59, 45.0)],
        },
        Row {
            case: "StorageResolution 1, twelve distinct values one second apart",
            metric: "OrderLatency",
            storage_resolution: Some(1),
            stored_span: 1,
            unit: Some("Milliseconds"),
            documents: vec![
                (0, 11.0),
                (1, 53.0),
                (2, 17.0),
                (3, 29.0),
                (4, 41.0),
                (5, 23.0),
                (6, 35.0),
                (7, 19.0),
                (8, 47.0),
                (9, 31.0),
                (10, 13.0),
                (11, 45.0),
            ],
        },
        Row {
            case: "StorageResolution 1, two documents inside one second and one later",
            metric: "OrderRetries",
            storage_resolution: Some(1),
            stored_span: 1,
            unit: None,
            documents: vec![(7, 3.0), (7, 4.0), (41, 9.5)],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let group = format!("/emf/sub-minute-reads-{index}");
        let namespace = format!("EmfSubMinuteReads{index}");
        group_with_stream(&router, case, &group, "emf").await;

        let mut declaration = json!({"Name": row.metric});
        if let Some(unit) = row.unit {
            declaration["Unit"] = json!(unit);
        }
        if let Some(resolution) = row.storage_resolution {
            declaration["StorageResolution"] = json!(resolution);
        }
        let directive = json!({
            "Namespace": &namespace,
            "Dimensions": [["Service", "Operation"]],
            "Metrics": [declaration],
        });
        let dimensions = read_dimensions(&[("Service", "checkout"), ("Operation", "PlaceOrder")]);

        let events: Vec<(i64, String)> = row
            .documents
            .iter()
            .map(|(second, value)| {
                let at_ms = (minute + second) * 1_000;
                let members: Vec<(&str, Value)> = vec![
                    ("Service", json!("checkout")),
                    ("Operation", json!("PlaceOrder")),
                    (row.metric, json!(value)),
                ];
                (at_ms, emf_document(at_ms, &directive, &members))
            })
            .collect();
        ingest(&router, case, &group, "emf", &events).await;

        for period in PERIODS {
            let expected = expected_windows(row.stored_span, period, &row.documents);
            let (actual, units) = read_windows(
                &router,
                case,
                &namespace,
                row.metric,
                &dimensions,
                minute,
                period,
            )
            .await;
            assert_eq!(
                actual, expected,
                "case {case:?}: a read at Period={period} must report {expected:?}, got {actual:?}"
            );
            let declared = row.unit.unwrap_or(UNIT_NONE);
            assert!(
                units.iter().all(|unit| unit == declared),
                "case {case:?}: a read at Period={period} must report the unit {declared:?} on \
                 every datapoint, got {units:?}"
            );
        }
    }
}

/// The two resolutions declared in ONE envelope are told apart by WHERE one sub-minute read places
/// their observations — not by one of them being absent from it.
#[tokio::test]
async fn one_sub_minute_read_places_the_two_resolutions_of_one_envelope_differently() {
    let router = build_router();
    let case = "one envelope declaring a regular- and a high-resolution metric";
    let minute = settled_minute();
    const GROUP: &str = "/emf/sub-minute-twins";
    const NAMESPACE: &str = "EmfSubMinuteTwins";
    /// The metric the envelope declares WITHOUT `StorageResolution`, so it is stored at
    /// 1-minute resolution.
    const REGULAR: &str = "OrderCount";
    /// Its twin, declared with `StorageResolution` 1.
    const HIGH: &str = "OrderLatency";
    /// How many documents the minute carries, one per second.
    const DOCUMENTS: i64 = 12;

    group_with_stream(&router, case, GROUP, "emf").await;
    let directive = json!({
        "Namespace": NAMESPACE,
        // Two dimension SETS, as the recorded envelope declares: the read below names each of
        // them, so neither projection of the regular-resolution series may come back empty.
        "Dimensions": [["Service", "Operation"], ["Service"]],
        "Metrics": [
            {"Name": REGULAR, "Unit": "Count"},
            {"Name": HIGH, "Unit": "Milliseconds", "StorageResolution": 1},
        ],
    });

    let events: Vec<(i64, String)> = (0..DOCUMENTS)
        .map(|second| {
            let at_ms = (minute + second) * 1_000;
            let members: Vec<(&str, Value)> = vec![
                ("Service", json!("checkout")),
                ("Operation", json!("PlaceOrder")),
                (REGULAR, json!(1.0)),
                // Distinct per document, so a per-second bucket reports its own observation.
                (HIGH, json!(10.0 + second as f64)),
            ];
            (at_ms, emf_document(at_ms, &directive, &members))
        })
        .collect();
    ingest(&router, case, GROUP, "emf", &events).await;

    let projections: [Vec<(&str, &str)>; 2] = [
        vec![("Service", "checkout"), ("Operation", "PlaceOrder")],
        vec![("Service", "checkout")],
    ];
    #[allow(clippy::cast_precision_loss)]
    let count = DOCUMENTS as f64;
    for projection in &projections {
        let dimensions = read_dimensions(projection);
        // The regular-resolution series: ONE bucket, stamped on the minute its observations were
        // truncated to, carrying every one of them.
        let (regular, units) = read_windows(
            &router, case, NAMESPACE, REGULAR, &dimensions, minute, 1,
        )
        .await;
        let expected = vec![Window {
            at: 0,
            sample_count: count,
            sum: count,
            minimum: 1.0,
            maximum: 1.0,
        }];
        assert_eq!(
            regular, expected,
            "case {case:?}: {projection:?} read at Period=1 must report {expected:?}, got \
             {regular:?}"
        );
        assert_eq!(
            units,
            vec!["Count".to_string()],
            "case {case:?}: {projection:?} read at Period=1 must report the declared unit, got \
             {units:?}"
        );

        // Its high-resolution twin, in the SAME response pair: one bucket per second instead.
        let (high, _units) =
            read_windows(&router, case, NAMESPACE, HIGH, &dimensions, minute, 1).await;
        let expected: Vec<Window> = (0..DOCUMENTS)
            .map(|second| {
                #[allow(clippy::cast_precision_loss)]
                let value = 10.0 + second as f64;
                Window {
                    at: second,
                    sample_count: 1.0,
                    sum: value,
                    minimum: value,
                    maximum: value,
                }
            })
            .collect();
        assert_eq!(
            high, expected,
            "case {case:?}: {projection:?} read at Period=1 must report one bucket per second, \
             got {high:?}"
        );

        // At the minute both resolutions agree: the high-resolution series folds into the one
        // window its twin is stored in.
        for metric in [REGULAR, HIGH] {
            let (minute_windows, _units) =
                read_windows(&router, case, NAMESPACE, metric, &dimensions, minute, MINUTE).await;
            assert_eq!(
                minute_windows.len(),
                1,
                "case {case:?}: {projection:?} {metric} read at Period=60 must report exactly one \
                 window, got {minute_windows:?}"
            );
            assert_eq!(
                minute_windows[0].at, 0,
                "case {case:?}: {projection:?} {metric} read at Period=60 must stamp its window on \
                 the minute, got {minute_windows:?}"
            );
            assert_eq!(
                minute_windows[0].sample_count, count,
                "case {case:?}: {projection:?} {metric} read at Period=60 must aggregate every \
                 document of the minute, got {minute_windows:?}"
            );
        }
    }
}
