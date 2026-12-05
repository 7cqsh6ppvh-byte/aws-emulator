// SPDX-License-Identifier: CC0-1.0

//! The resolution `BatchPutMetrics` stores a data point's `Timestamp` at, over the class of
//! instants a request can name.
//!
//! RULE: every instant the modelled `Timestamp` can hold is storable — no point is refused
//! for the instant it names — and the coordinate it is stored at is that instant quantised
//! DOWN to the millisecond, so two points of one series and one `Step` that differ only
//! BELOW the millisecond share a coordinate: the second is a re-write of the first when it
//! carries the same `Value` (accepted, storing nothing new) and `CONFLICT_ERROR` at its own
//! index when it carries a different one, while points differing at or above the
//! millisecond, or in the second, or in the `Step`, are distinct points that are all stored.
//!
//! The suite drives the real wire path (`MultiServiceRouter::dispatch` with a restJson1
//! request) through `BatchPutMetrics`, reads what was stored back through `BatchGetMetrics`,
//! and inspects the shared store for the sub-second coordinate the response body does not
//! carry.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::ComAmazonawsSagemakermetricsSagemakermetricsserviceState as MetricsState;
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The epoch second the instants of this suite sit in.
const T0: i64 = 1_700_000_000;

/// [`T0`] as the number a request states its instant as.
const T0_SECONDS: f64 = 1_700_000_000.0;

/// The `Period`/`XAxisType` pair that keys a read to the iteration axis, so one point per
/// `Step` reads back at the step it was written with.
const ITERATION_NUMBER: &str = "IterationNumber";

/// Sub-second offsets are written as NEGATIVE POWERS OF TWO so that every instant in this
/// suite is exactly representable in the double the JSON number becomes: the millisecond a
/// row expects is then the arithmetic truncation of the offset, with no float rounding of
/// the test's own making. `RawMetricData.Timestamp` binds no `@timestampFormat`
/// (`smithy_query(query="shape",shape="RawMetricData")`), so this protocol reads such a
/// number as epoch seconds with a fractional remainder.
///
/// 1/512 s = 1.953125 ms — past the first millisecond, short of the second.
const MS_1_953125: f64 = 1.0 / 512.0;
/// 1/1024 s = 0.9765625 ms — adding it to [`MS_1_953125`] crosses into the next millisecond.
const MS_0_9765625: f64 = 1.0 / 1024.0;
/// 1023/1024 s = 999.0234375 ms — inside the LAST millisecond of a second.
const MS_999_0234375: f64 = 1023.0 / 1024.0;
/// 1/4096 s = 0.244140625 ms — a remainder shorter than one millisecond.
const MS_0_244140625: f64 = 1.0 / 4096.0;
/// 1/1048576 s = 0.00095367431640625 ms — a remainder far below one millisecond.
const MS_0_00095: f64 = 1.0 / 1_048_576.0;
/// Half of [`MS_0_00095`], used to name an instant just BEFORE another one.
const MS_0_00047: f64 = 1.0 / 2_097_152.0;

/// One emulator with this service mounted on a single shared engine, exactly as the router
/// mounts it in production, plus that engine — the store is read directly for the stored
/// sub-second coordinate, which no response body reports.
fn emulator_with_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signatures are the framework's business and are not what this suite pins.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// Dispatch one restJson1 request and return `(status, parsed body)`.
async fn send(router: &MultiServiceRouter, method: &str, path: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://metrics.sagemaker.us-east-1.amazonaws.com{path}"))
        .header("host", "metrics.sagemaker.us-east-1.amazonaws.com")
        .header("content-type", "application/json")
        // The SigV4 credential scope is how the router picks the service; the signature
        // itself is not verified here (authentication is off above).
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20261122/us-east-1/sagemaker/aws4_request, \
             SignedHeaders=host, Signature=not-verified",
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("serialize the request body"),
        ))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or_else(|error| {
            panic!(
                "{method} {path}: response body is not JSON ({error}): {:?}",
                String::from_utf8_lossy(response.body())
            )
        })
    };
    (status, parsed)
}

/// Put one data point and return the per-index `(Code, MetricIndex)` entries the call
/// reported, asserting the batch itself was served.
async fn put_point(
    router: &MultiServiceRouter,
    case: &str,
    component: &str,
    metric_name: &str,
    timestamp: f64,
    step: i32,
    value: f64,
) -> Vec<(Option<String>, Option<i64>)> {
    let (status, body) = send(
        router,
        "PUT",
        "/BatchPutMetrics",
        &json!({
            "TrialComponentName": component,
            "MetricData": [{
                "MetricName": metric_name,
                "Timestamp": timestamp,
                "Step": step,
                "Value": value,
            }],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: a point's fate is reported inside a 200, got {status} ({body:?})"
    );
    body["Errors"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected Errors, got {body:?}"))
        .iter()
        .map(|entry| {
            (
                entry["Code"].as_str().map(str::to_string),
                entry["MetricIndex"].as_i64(),
            )
        })
        .collect()
}

/// The stored `(epoch second, millisecond within it, step, value)` of every point of one
/// series, in the order the store keeps them.
fn stored_series(
    engine: &engine::InMemoryEngine,
    component: &str,
    metric_name: &str,
) -> Vec<(i64, u32, Option<i32>, f64)> {
    engine
        .state::<MetricsState>()
        .lock()
        .series(component, metric_name)
        .iter()
        .map(|datum| {
            (
                datum.epoch_second,
                datum.subsec_millis,
                datum.step,
                datum.value,
            )
        })
        .collect()
}

/// The `(XAxisValues, MetricValues)` one iteration-axis query answers with.
async fn read_series(
    router: &MultiServiceRouter,
    case: &str,
    metric_name: &str,
    component: &str,
) -> (Vec<i64>, Vec<f64>) {
    let (status, body) = send(
        router,
        "POST",
        "/BatchGetMetrics",
        &json!({
            "MetricQueries": [{
                "MetricName": metric_name,
                "ResourceArn": format!(
                    "arn:aws:sagemaker:us-east-1:123456789012:experiment-trial-component/{component}"
                ),
                "MetricStat": "Last",
                "Period": ITERATION_NUMBER,
                "XAxisType": ITERATION_NUMBER,
            }],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the read-back must be served, got {status} ({body:?})"
    );
    let result = &body["MetricQueryResults"][0];
    let x_axis_values = result["XAxisValues"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {case:?}: an answered query carries XAxisValues: {result:?}")
        })
        .iter()
        .map(|value| {
            value.as_i64().unwrap_or_else(|| {
                panic!("case {case:?}: XAxisValues entries are longs: {result:?}")
            })
        })
        .collect();
    let metric_values = result["MetricValues"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {case:?}: an answered query carries MetricValues: {result:?}")
        })
        .iter()
        .map(|value| {
            value.as_f64().unwrap_or_else(|| {
                panic!("case {case:?}: MetricValues entries are doubles: {result:?}")
            })
        })
        .collect();
    (x_axis_values, metric_values)
}

/// RULE: a point is stored at the instant it names quantised DOWN to the millisecond — the
/// epoch second it falls in, plus the whole milliseconds of its remainder — and no instant
/// the modelled `Timestamp` can hold is refused for the instant it names.
#[tokio::test]
async fn an_instant_is_stored_as_its_second_and_the_millisecond_within_it() {
    let (router, engine) = emulator_with_engine();
    let component = "tc-instant-resolution";

    // case, the instant the point names, the (epoch second, millisecond) it must be stored
    // at.
    let rows: [(&str, f64, i64, u32); 9] = [
        ("a whole epoch second", T0_SECONDS, T0, 0),
        ("half a second past it", T0_SECONDS + 0.5, T0, 500),
        ("a quarter second past it", T0_SECONDS + 0.25, T0, 250),
        (
            "a remainder past the first millisecond, short of the second",
            T0_SECONDS + MS_1_953125,
            T0,
            1,
        ),
        (
            "a remainder inside the last millisecond of the second",
            T0_SECONDS + MS_999_0234375,
            T0,
            999,
        ),
        (
            "a remainder shorter than one millisecond",
            T0_SECONDS + MS_0_244140625,
            T0,
            0,
        ),
        (
            "a remainder far below one millisecond",
            T0_SECONDS + MS_0_00095,
            T0,
            0,
        ),
        ("the epoch itself", 0.0, 0, 0),
        ("a whole second before 1970", -1.0, -1, 0),
    ];

    for (index, (case, timestamp, epoch_second, subsec_millis)) in rows.into_iter().enumerate() {
        // Its own series per row, so what a row stored is read back on its own.
        let metric = format!("instant-{index}");
        let value = f64::from(i32::try_from(index).expect("a small row count")) + 0.5;
        let errors = put_point(&router, case, component, &metric, timestamp, 0, value).await;
        assert!(
            errors.is_empty(),
            "case {case:?}: every instant the modelled Timestamp can hold is storable, got \
             {errors:?}"
        );

        let stored = stored_series(&engine, component, &metric);
        assert_eq!(
            stored,
            vec![(epoch_second, subsec_millis, Some(0), value)],
            "case {case:?}: expected the point at second {epoch_second} millisecond \
             {subsec_millis}, got {stored:?}"
        );

        let read = read_series(&router, case, &metric, component).await;
        assert_eq!(
            read,
            (vec![0], vec![value]),
            "case {case:?}: the stored point reads back, got {read:?}"
        );
    }
}

/// One row of the coordinate table: the next point a series is offered, and what the store
/// must hold afterwards.
struct Row {
    /// What the row is about, named in every assertion of it.
    case: &'static str,
    /// The instant the point states, as the request's JSON number.
    timestamp: f64,
    /// `RawMetricData.Step`.
    step: i32,
    /// `RawMetricData.Value`.
    value: f64,
    /// The per-index `Code` this point must be answered with, `None` when the series
    /// accepts it.
    code: Option<&'static str>,
    /// The whole series afterwards, as `(epoch second, millisecond, step, value)`.
    expected: Vec<(i64, u32, Option<i32>, f64)>,
}

/// RULE: the stored coordinate is the instant quantised down to the millisecond, so two
/// points of one series and one `Step` differing only BELOW the millisecond share it — the
/// second is accepted and stores nothing new when its `Value` is identical and is
/// `CONFLICT_ERROR` at its own index when it differs — while a point differing at or above
/// the millisecond, in the second, or in the `Step` occupies its own coordinate and is
/// stored.
#[tokio::test]
async fn points_differing_only_below_the_millisecond_share_one_coordinate() {
    let (router, engine) = emulator_with_engine();
    let component = "tc-instant-coordinate";
    let metric = "loss";
    // The point every row below is written against: 1.953125 ms past the second, so it is
    // stored at millisecond 1.
    let base_timestamp = T0_SECONDS + MS_1_953125;
    let base = (T0, 1, Some(0), 1.0);
    let errors =
        put_point(&router, "the first point", component, metric, base_timestamp, 0, 1.0).await;
    assert!(
        errors.is_empty(),
        "case \"the first point\": the series' first point is stored, got {errors:?}"
    );

    // case, the instant the next point names, its step, its value, the per-index code it
    // must be answered with (`None` for a point the series accepts), and the whole series
    // afterwards.
    let rows: Vec<Row> = vec![
        Row {
            case: "a sibling below the millisecond carrying the same value",
            timestamp: base_timestamp + MS_0_00095,
            step: 0,
            value: 1.0,
            code: None,
            expected: vec![base],
        },
        Row {
            case: "a sibling below the millisecond carrying a different value",
            timestamp: base_timestamp + MS_0_00095,
            step: 0,
            value: 2.0,
            code: Some("CONFLICT_ERROR"),
            expected: vec![base],
        },
        Row {
            case: "a sibling below the millisecond and EARLIER, carrying a different value",
            timestamp: base_timestamp - MS_0_00047,
            step: 0,
            value: 3.0,
            code: Some("CONFLICT_ERROR"),
            expected: vec![base],
        },
        Row {
            case: "a sibling below the millisecond at another step",
            timestamp: base_timestamp + MS_0_00095,
            step: 1,
            value: 4.0,
            code: None,
            expected: vec![base, (T0, 1, Some(1), 4.0)],
        },
        Row {
            case: "a sibling a whole millisecond later",
            timestamp: base_timestamp + MS_0_9765625,
            step: 0,
            value: 5.0,
            code: None,
            expected: vec![base, (T0, 1, Some(1), 4.0), (T0, 2, Some(0), 5.0)],
        },
        Row {
            case: "a sibling with the same remainder in the next second",
            timestamp: base_timestamp + 1.0,
            step: 0,
            value: 6.0,
            code: None,
            expected: vec![
                base,
                (T0, 1, Some(1), 4.0),
                (T0, 2, Some(0), 5.0),
                (T0 + 1, 1, Some(0), 6.0),
            ],
        },
    ];

    for Row {
        case,
        timestamp,
        step,
        value,
        code,
        expected,
    } in rows
    {
        let errors = put_point(&router, case, component, metric, timestamp, step, value).await;
        match code {
            None => assert!(
                errors.is_empty(),
                "case {case:?}: the point is accepted, got {errors:?}"
            ),
            Some(code) => assert_eq!(
                errors,
                vec![(Some(code.to_string()), Some(0))],
                "case {case:?}: expected {code} at the point's own index, got {errors:?}"
            ),
        }
        let stored = stored_series(&engine, component, metric);
        assert_eq!(
            stored, expected,
            "case {case:?}: expected the series to hold {expected:?}, got {stored:?}"
        );
    }
}
