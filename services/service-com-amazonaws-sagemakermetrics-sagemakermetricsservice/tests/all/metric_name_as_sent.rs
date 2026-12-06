// SPDX-License-Identifier: CC0-1.0

//! The ONE rule `BatchPutMetrics` applies to a data point's `MetricName`, over the whole
//! class of names a request can carry.
//!
//! RULE: a name that states a value WITHIN the constraints its member models is an opaque
//! series key — the point is stored under that name exactly as sent and reads back under the
//! same name, whatever its characters or surrounding blanks; the only names not stored are
//! the ones the per-index codes own, a name stating no value at all (`INTERNAL_ERROR`) and a
//! name outside the modelled `@length 1..255`/`@pattern ^.+$` (`VALIDATION_ERROR`), each
//! refused for its own index while every sibling point of the batch is ingested. The store's
//! own name cap ([`MAX_NAME_BYTES`]) sits BEHIND that modelled maximum, so no request this
//! service serves reaches it.
//!
//! The suite drives the real wire path (`MultiServiceRouter::dispatch` with a restJson1
//! request) through `BatchPutMetrics` and reads every stored name back through
//! `BatchGetMetrics`, and inspects the shared store where a refused point must have left
//! no series behind.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::state::MAX_NAME_BYTES;
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::ComAmazonawsSagemakermetricsSagemakermetricsserviceState as MetricsState;
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The epoch second every point in this suite is written at.
const T0: i64 = 1_700_000_000;

/// The `Period`/`XAxisType` pair that keys a read to the iteration axis, so one point per
/// name reads back at the step it was written with.
const ITERATION_NUMBER: &str = "IterationNumber";

/// The series every case writes a sibling point into: it must be ingested whatever the
/// case's own name does.
const SIBLING: &str = "anchor";

/// What this handler must do with a point naming a series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// Stored under the name as sent, and read back under that same name.
    Stored,
    /// Reported at the point's own index with this per-index `Code`, storing nothing.
    Refused(&'static str),
}

/// One emulator with this service mounted on a single shared engine, exactly as the router
/// mounts it in production, plus that engine — the store is read directly where a refused
/// point must have created no series.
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

/// One `RawMetricData` entry.
fn point(metric_name: &str, step: i32, value: f64) -> Value {
    json!({
        "MetricName": metric_name,
        "Timestamp": T0,
        "Step": step,
        "Value": value,
    })
}

/// One `MetricQuery` reading `metric_name`'s series of `component` on the iteration axis.
fn query(metric_name: &str, component: &str) -> Value {
    json!({
        "MetricName": metric_name,
        "ResourceArn": format!(
            "arn:aws:sagemaker:us-east-1:123456789012:experiment-trial-component/{component}"
        ),
        "MetricStat": "Last",
        "Period": ITERATION_NUMBER,
        "XAxisType": ITERATION_NUMBER,
    })
}

/// The `(XAxisValues, MetricValues)` one query answers with, each as the list the response
/// carried — empty lists for a name the store holds no point under.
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
        &json!({ "MetricQueries": [query(metric_name, component)] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the read-back must be served, got {status} ({body:?})"
    );
    let result = &body["MetricQueryResults"][0];
    let x_axis_values = result["XAxisValues"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: an answered query carries XAxisValues: {result:?}"))
        .iter()
        .map(|value| {
            value
                .as_i64()
                .unwrap_or_else(|| panic!("case {case:?}: XAxisValues entries are longs: {result:?}"))
        })
        .collect();
    let metric_values = result["MetricValues"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {case:?}: an answered query carries MetricValues: {result:?}")
        })
        .iter()
        .map(|value| {
            value
                .as_f64()
                .unwrap_or_else(|| panic!("case {case:?}: MetricValues entries are doubles: {result:?}"))
        })
        .collect();
    (x_axis_values, metric_values)
}

/// Whether the store holds a series under EXACTLY `metric_name` for `component`.
fn store_holds_series(
    engine: &engine::InMemoryEngine,
    component: &str,
    metric_name: &str,
) -> bool {
    engine
        .state::<MetricsState>()
        .lock()
        .components
        .get(component)
        .is_some_and(|metrics| metrics.series.contains_key(metric_name))
}

/// RULE: every `MetricName` that states a value within the constraints its member models is
/// stored as sent and reads back under that same name; a name stating no value is
/// `INTERNAL_ERROR` and a name outside those constraints is `VALIDATION_ERROR`, each at its
/// own index, storing nothing and leaving the batch's other points ingested.
#[tokio::test]
async fn a_metric_name_is_stored_as_sent_unless_it_states_nothing_or_breaks_its_modelled_bounds()
{
    let (router, engine) = emulator_with_engine();
    let component = "tc-name-rule";

    // `RawMetricData.MetricName` is modelled `@length 1..255 @pattern ^.+$`
    // (smithy_query query="shape" shape="RawMetricData"), and a Smithy `@length` over a
    // string counts CHARACTERS — so the bound is exercised at that maximum and one past it,
    // in single-byte and in three-byte characters alike.
    let at_modelled_length = "n".repeat(255);
    let past_modelled_length = "n".repeat(256);
    let wide_at_modelled_length = "\u{640d}".repeat(255);
    let wide_past_modelled_length = "\u{640d}".repeat(256);
    // Past the store's own name cap as well, which the modelled maximum now sits in front
    // of: the name is refused for the modelled bound, not for the store's.
    let past_the_store_cap = "n".repeat(MAX_NAME_BYTES + 1);

    // case, the name the point states, its value, what the handler must do with it.
    let cases: Vec<(&str, &str, f64, Fate)> = vec![
        ("a word", "loss", 1.5, Fate::Stored),
        ("one non-blank character", "x", 2.5, Fate::Stored),
        ("blanks around a word", "  val-loss  ", 3.5, Fate::Stored),
        ("characters outside ASCII", "\u{640d}\u{5931}-loss", 4.5, Fate::Stored),
        (
            "a name at the modelled maximum length",
            &at_modelled_length,
            5.5,
            Fate::Stored,
        ),
        (
            "a multi-byte name at the modelled maximum length",
            &wide_at_modelled_length,
            6.5,
            Fate::Stored,
        ),
        ("nothing at all", "", 7.5, Fate::Refused("INTERNAL_ERROR")),
        ("one space", " ", 8.5, Fate::Refused("INTERNAL_ERROR")),
        (
            "blanks of several kinds",
            " \t\r\n ",
            9.5,
            Fate::Refused("INTERNAL_ERROR"),
        ),
        (
            "one character past the modelled maximum length",
            &past_modelled_length,
            10.5,
            Fate::Refused("VALIDATION_ERROR"),
        ),
        (
            "a multi-byte name past the modelled maximum length",
            &wide_past_modelled_length,
            11.5,
            Fate::Refused("VALIDATION_ERROR"),
        ),
        (
            "a name past the store's own name cap",
            &past_the_store_cap,
            12.5,
            Fate::Refused("VALIDATION_ERROR"),
        ),
    ];

    for (index, (case, name, value, fate)) in cases.iter().enumerate() {
        let step = i32::try_from(index).expect("one step per case fits in an integer");
        let (status, body) = send(
            &router,
            "PUT",
            "/BatchPutMetrics",
            &json!({
                "TrialComponentName": component,
                "MetricData": [
                    point(SIBLING, step, f64::from(step)),
                    point(name, step, *value),
                ],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a point's fate is reported inside a 200, got {status} ({body:?})"
        );
        let errors = body["Errors"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected Errors, got {body:?}"));

        match fate {
            Fate::Stored => {
                assert!(
                    errors.is_empty(),
                    "case {case:?}: a name stating a value within the modelled bounds is \
                     stored, got {errors:?}"
                );
                assert!(
                    store_holds_series(&engine, component, name),
                    "case {case:?}: the series key is the name as sent, got {:?}",
                    engine
                        .state::<MetricsState>()
                        .lock()
                        .components
                        .get(component)
                        .map(|metrics| metrics.series.keys().cloned().collect::<Vec<_>>()),
                );
                let read = read_series(&router, case, name, component).await;
                assert_eq!(
                    read,
                    (vec![i64::from(step)], vec![*value]),
                    "case {case:?}: the point reads back under the name as sent, got {read:?}"
                );
                // Nothing is trimmed OFF a name: the trimmed spelling is another series,
                // and this batch wrote no point into it.
                let trimmed = name.trim();
                if trimmed != *name {
                    let read = read_series(&router, case, trimmed, component).await;
                    assert_eq!(
                        read,
                        (Vec::new(), Vec::new()),
                        "case {case:?}: the trimmed name {trimmed:?} names another, empty series, got {read:?}"
                    );
                }
            }
            Fate::Refused(code) => {
                assert_eq!(
                    errors.len(),
                    1,
                    "case {case:?}: only the offending point is reported, got {errors:?}"
                );
                assert_eq!(
                    (errors[0]["Code"].as_str(), errors[0]["MetricIndex"].as_i64()),
                    (Some(*code), Some(1)),
                    "case {case:?}: expected {code} at the offending point's index, got {errors:?}"
                );
                assert!(
                    !store_holds_series(&engine, component, name),
                    "case {case:?}: a refused point stores nothing, yet a series exists for its name"
                );
            }
        }
    }

    // Every case's sibling point was ingested, so the shared series holds one point per
    // case at the step that case wrote.
    let count = i32::try_from(cases.len()).expect("a small case count");
    let steps: Vec<i64> = (0..count).map(i64::from).collect();
    let values: Vec<f64> = (0..count).map(f64::from).collect();
    let read = read_series(&router, "every sibling point", SIBLING, component).await;
    assert_eq!(
        read,
        (steps, values),
        "case \"every sibling point\": every batch's sibling is ingested whatever the name \
         beside it did, got {read:?}"
    );
}
