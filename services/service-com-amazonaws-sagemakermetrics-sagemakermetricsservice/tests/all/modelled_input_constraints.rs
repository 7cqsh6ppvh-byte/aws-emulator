// SPDX-License-Identifier: CC0-1.0

//! What `BatchPutMetrics` does with a value outside the modelled constraints of the member
//! it arrived in, over the whole class of such values.
//!
//! RULE: this operation judges what it is asked to ingest against the constraints the model
//! declares, each at the level of the member it belongs to \u2014 the trial component the WHOLE
//! batch names has to be a value `ExperimentEntityName`'s grammar admits
//! (`@length 1..120`, `@pattern ^[a-z0-9](-*[a-z0-9]){0,119}$`, the "must be entirely
//! lowercase" rule its documentation states), or the call names no trial component to
//! associate metrics with and is refused whole with HTTP 400 `ValidationException` and the
//! sentence `Invalid resource.`, ingesting nothing; and ONE DATA POINT whose own values lie
//! outside what its modelled shape declares (`MetricName` `@length 1..255 @pattern ^.+$`,
//! `Step` `@range min 0`) failed validation, so it is reported at its own index inside a 200
//! with the modelled code `VALIDATION_ERROR`, stores nothing, and leaves every sibling point
//! of the same batch ingested.
//!
//! Every bound and expression a row is built from is the model's own, as
//! `smithy_query(query="shape",shape="ExperimentEntityName,MetricName,Step,RawMetricData")`
//! reports it; each is exercised AT the published bound and one past it.
//!
//! The suite drives the real wire path (`MultiServiceRouter::dispatch` with a restJson1
//! request), reads every ingested point back through `BatchGetMetrics`, and inspects the
//! shared store where a refused call or point must have left nothing behind.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::ComAmazonawsSagemakermetricsSagemakermetricsserviceState as MetricsState;
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The epoch second every point in this suite is written at.
const T0: i64 = 1_700_000_000;

/// The `Period`/`XAxisType` pair that keys a read to the iteration axis, so a point reads
/// back at the step it was written with.
const ITERATION_NUMBER: &str = "IterationNumber";

/// The `Period` that keys a read to the timestamp axis, which is how a point written
/// WITHOUT a step is read back: such a point has no iteration to be bucketed by
/// (`crate::ops::batch_get_metrics`).
const ONE_HOUR: &str = "OneHour";

/// The `XAxisType` of that same read. See [`ONE_HOUR`].
const TIMESTAMP: &str = "Timestamp";

/// The first epoch second of the hour [`T0`] falls in, which is the bucket a timestamp-axis
/// read reports a point of that hour under.
const T0_HOUR: i64 = T0 - T0 % 3_600;

/// The series each per-point row writes a sibling point into: it must be ingested whatever
/// the row's own point does.
const SIBLING: &str = "anchor";

/// The sentence a call that states no trial component this service can associate metrics
/// with is refused with, as `crate::service::envelope::INVALID_RESOURCE` states it.
const INVALID_RESOURCE: &str = "Invalid resource.";

/// The error code that refusal carries.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// One emulator with this service mounted on a single shared engine, exactly as the router
/// mounts it, plus that engine \u2014 the store is read directly where a refused call or point
/// must have written nothing.
fn emulator_with_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signatures are the framework's business and are not what this suite pins.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// What one answer carries: the status, the parsed body and the error type the response
/// header named.
struct Answer {
    status: u16,
    body: Value,
    error_type: Option<String>,
}

impl Answer {
    /// The sentence the answer states, under either spelling of the member this service
    /// words a refusal in.
    fn message(&self) -> Option<&str> {
        self.body
            .get("message")
            .or_else(|| self.body.get("Message"))
            .and_then(Value::as_str)
    }
}

/// Dispatch one restJson1 request.
async fn send(router: &MultiServiceRouter, method: &str, path: &str, body: &Value) -> Answer {
    let request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://metrics.sagemaker.us-east-1.amazonaws.com{path}"
        ))
        .header("host", "metrics.sagemaker.us-east-1.amazonaws.com")
        .header("content-type", "application/json")
        // The SigV4 credential scope is how the router picks the service; the signature
        // itself is not verified here (authentication is off above).
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20261205/us-east-1/sagemaker/aws4_request, \
             SignedHeaders=host, Signature=not-verified",
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("serialize the request body"),
        ))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let body = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or_else(|error| {
            panic!(
                "{method} {path}: response body is not JSON ({error}): {:?}",
                String::from_utf8_lossy(response.body())
            )
        })
    };
    Answer {
        status,
        body,
        error_type,
    }
}

/// One `RawMetricData` entry, with `Step` stated only when the row states one.
fn point(metric_name: &str, step: Option<i32>, value: f64) -> Value {
    let mut entry = json!({
        "MetricName": metric_name,
        "Timestamp": T0,
        "Value": value,
    });
    if let Some(step) = step {
        entry["Step"] = json!(step);
    }
    entry
}

/// One `MetricQuery` reading `metric_name`'s series of `component` on one axis.
fn query(metric_name: &str, component: &str, period: &str, axis: &str) -> Value {
    json!({
        "MetricName": metric_name,
        "ResourceArn": format!(
            "arn:aws:sagemaker:us-east-1:123456789012:experiment-trial-component/{component}"
        ),
        "MetricStat": "Last",
        "Period": period,
        "XAxisType": axis,
    })
}

/// The `(XAxisValues, MetricValues)` one query answers with \u2014 empty lists for a series the
/// store holds no point for.
async fn read_series(
    router: &MultiServiceRouter,
    case: &str,
    metric_name: &str,
    component: &str,
    period: &str,
    axis: &str,
) -> (Vec<i64>, Vec<f64>) {
    let answer = send(
        router,
        "POST",
        "/BatchGetMetrics",
        &json!({ "MetricQueries": [query(metric_name, component, period, axis)] }),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the read-back must be served, got {} ({:?})",
        answer.status, answer.body
    );
    let result = &answer.body["MetricQueryResults"][0];
    let numbers = |member: &str| -> Vec<f64> {
        result[member]
            .as_array()
            .unwrap_or_else(|| {
                panic!("case {case:?}: an answered query carries {member}: {result:?}")
            })
            .iter()
            .map(|value| {
                value.as_f64().unwrap_or_else(|| {
                    panic!("case {case:?}: {member} entries are numbers: {result:?}")
                })
            })
            .collect()
    };
    #[allow(clippy::cast_possible_truncation)]
    let x_axis_values = numbers("XAxisValues").into_iter().map(|x| x as i64).collect();
    (x_axis_values, numbers("MetricValues"))
}

/// [`read_series`] on the iteration axis, which is how every point this suite writes with a
/// step is read back.
async fn iteration_read(
    router: &MultiServiceRouter,
    case: &str,
    metric_name: &str,
    component: &str,
) -> (Vec<i64>, Vec<f64>) {
    read_series(
        router,
        case,
        metric_name,
        component,
        ITERATION_NUMBER,
        ITERATION_NUMBER,
    )
    .await
}

/// Whether the store holds a trial component under EXACTLY `component`.
fn store_holds_component(engine: &engine::InMemoryEngine, component: &str) -> bool {
    engine
        .state::<MetricsState>()
        .lock()
        .components
        .contains_key(component)
}

/// Whether the store holds a series under EXACTLY `metric_name` for `component`.
fn store_holds_series(engine: &engine::InMemoryEngine, component: &str, metric_name: &str) -> bool {
    engine
        .state::<MetricsState>()
        .lock()
        .components
        .get(component)
        .is_some_and(|metrics| metrics.series.contains_key(metric_name))
}

/// RULE: a `BatchPutMetrics` whose `TrialComponentName` is a value `ExperimentEntityName`'s
/// modelled grammar admits ingests its points under that name; any other value names no
/// trial component, so the whole call is refused HTTP 400 `ValidationException` with the
/// sentence `Invalid resource.` and nothing is ingested.
///
/// The rows differ along what that grammar generalises over: the case of a letter, the
/// characters a name is made of, where a hyphen sits, the blanks around or inside it, and
/// the length \u2014 at the modelled maximum of 120 characters and one past it.
#[tokio::test]
async fn a_trial_component_name_outside_the_modelled_grammar_refuses_the_whole_call() {
    let (router, engine) = emulator_with_engine();

    // `ExperimentEntityName` is `@length 1..120` with
    // `@pattern ^[a-z0-9](-*[a-z0-9]){0,119}$`
    // (smithy_query query="shape" shape="ExperimentEntityName"): the pattern admits
    // lowercase letters and digits with hyphens between them, so a name is exercised at
    // that maximum length and one character past it.
    let at_max_length = "a".repeat(120);
    let past_max_length = "a".repeat(121);

    // (case, the `TrialComponentName` the call states, whether the grammar admits it)
    let cases: Vec<(&str, &str, bool)> = vec![
        ("one lowercase letter", "a", true),
        ("one digit", "0", true),
        ("lowercase letters and digits", "tc1", true),
        ("single hyphens inside the name", "tc-1-run", true),
        ("several hyphens inside the name", "tc--1", true),
        ("at the modelled maximum length", &at_max_length, true),
        (
            "one character past the modelled maximum length",
            &past_max_length,
            false,
        ),
        ("an uppercase letter", "tc-A", false),
        ("entirely uppercase", "TC", false),
        ("an underscore", "tc_1", false),
        ("a dot", "tc.1", false),
        ("a path separator", "tc/sub", false),
        ("a trailing hyphen", "tc-", false),
        ("a leading hyphen", "-tc", false),
        ("a blank inside the name", "tc 1", false),
        ("blanks around a name the grammar admits", "  tc  ", false),
        ("characters outside ASCII", "tc-\u{640d}", false),
        // A name that states no value is refused the same way, which is the answer this
        // service already words for a call carrying no value for the member at all.
        ("a name of blanks", "   ", false),
        ("nothing at all", "", false),
    ];

    for (index, (case, component, admitted)) in cases.iter().enumerate() {
        let step = i32::try_from(index).expect("one step per case fits in an integer");
        let value = f64::from(step) + 0.5;
        let answer = send(
            &router,
            "PUT",
            "/BatchPutMetrics",
            &json!({
                "TrialComponentName": component,
                "MetricData": [point("loss", Some(step), value)],
            }),
        )
        .await;

        if *admitted {
            assert_eq!(
                answer.status, 200,
                "case {case:?}: a name the modelled grammar admits is served, got {} ({:?})",
                answer.status, answer.body
            );
            assert_eq!(
                answer.body["Errors"].as_array().map(Vec::len),
                Some(0),
                "case {case:?}: every point was ingested, so Errors is [], got {:?}",
                answer.body
            );
            assert!(
                store_holds_component(&engine, component),
                "case {case:?}: the store key is the name as sent, got {:?}",
                engine
                    .state::<MetricsState>()
                    .lock()
                    .components
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>(),
            );
            let read = iteration_read(&router, case, "loss", component).await;
            assert_eq!(
                read,
                (vec![i64::from(step)], vec![value]),
                "case {case:?}: the point reads back under the name it was ingested under, \
                 got {read:?}"
            );
            continue;
        }

        assert_eq!(
            answer.status, 400,
            "case {case:?}: a name outside the modelled grammar names no trial component, \
             so the call is refused, got {} ({:?})",
            answer.status, answer.body
        );
        assert_eq!(
            answer.message(),
            Some(INVALID_RESOURCE),
            "case {case:?}: expected the sentence {INVALID_RESOURCE:?}, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.error_type.as_deref(),
            Some(VALIDATION_EXCEPTION),
            "case {case:?}: expected the code {VALIDATION_EXCEPTION}, got {:?}",
            answer.error_type
        );
        assert!(
            !store_holds_component(&engine, component),
            "case {case:?}: a refused call ingests nothing, yet the store holds that name"
        );
        let read = iteration_read(&router, case, "loss", component).await;
        assert_eq!(
            read,
            (Vec::new(), Vec::new()),
            "case {case:?}: a refused call stored no point, got {read:?}"
        );
    }
}

/// What this handler must do with one data point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// Stored, and read back at the coordinate it states.
    Ingested,
    /// Reported at the point's own index with this modelled `Code`, storing nothing.
    Refused(&'static str),
}

/// RULE: one data point whose own values lie outside the constraints `RawMetricData`
/// declares for them failed validation, so it is reported at its own index inside a 200
/// with the modelled `VALIDATION_ERROR` code and stores nothing, while every sibling point
/// of the same batch is ingested.
///
/// The rows differ along which member carries the value (`MetricName`, `Step`), along the
/// bound it is held to (a length at the modelled maximum of 255 characters and one past it,
/// a range at the modelled minimum of 0 and one below it, each also far past the bound) and
/// along what a member states at all \u2014 a `Step` the request omits states no value to judge,
/// and a name that states no value is the `INTERNAL_ERROR` this service already reports,
/// which is judged ahead of the modelled bounds.
#[tokio::test]
async fn a_data_point_outside_its_modelled_constraints_is_reported_at_its_own_index() {
    let (router, engine) = emulator_with_engine();
    let component = "tc-point-constraints";

    // `RawMetricData.MetricName` is `@length 1..255 @pattern ^.+$` and `RawMetricData.Step`
    // is `@range min 0` with no maximum (smithy_query query="shape"
    // shape="RawMetricData,MetricName,Step"), so a name is exercised at that maximum length
    // and one character past it, and a step at that minimum and one below it.
    let at_max_length = "m".repeat(255);
    let past_max_length = "m".repeat(256);
    // Far past the modelled maximum, and past the store's own name cap as well: the
    // modelled bound is judged in front of the store, so this is a validation fault rather
    // than a resource one.
    let far_past_max_length = "m".repeat(4_097);

    // (case, the `MetricName` the point states, the `Step` it states, its fate)
    let cases: Vec<(&str, &str, Option<i32>, Fate)> = vec![
        ("a word", "loss", Some(0), Fate::Ingested),
        ("no step at all", "no-step", None, Fate::Ingested),
        (
            "the widest step the member's width holds",
            "widest-step",
            Some(i32::MAX),
            Fate::Ingested,
        ),
        ("blanks around a name", "  val-loss  ", Some(1), Fate::Ingested),
        (
            "characters outside ASCII",
            "\u{640d}\u{5931}-loss",
            Some(2),
            Fate::Ingested,
        ),
        (
            "a name at the modelled maximum length",
            &at_max_length,
            Some(3),
            Fate::Ingested,
        ),
        (
            "a name one character past the modelled maximum length",
            &past_max_length,
            Some(4),
            Fate::Refused("VALIDATION_ERROR"),
        ),
        (
            "a name far past the modelled maximum length",
            &far_past_max_length,
            Some(5),
            Fate::Refused("VALIDATION_ERROR"),
        ),
        (
            "one step below the modelled minimum",
            "negative-step",
            Some(-1),
            Fate::Refused("VALIDATION_ERROR"),
        ),
        (
            "the most negative step the member's width holds",
            "most-negative-step",
            Some(i32::MIN),
            Fate::Refused("VALIDATION_ERROR"),
        ),
        (
            "a name past the modelled length AND a step below the minimum",
            &past_max_length,
            Some(-7),
            Fate::Refused("VALIDATION_ERROR"),
        ),
        // A member that states no value is read as unset rather than as a value to judge,
        // so it is the per-index code this service already reports for a point naming no
        // series at all.
        ("a name stating nothing", "", Some(6), Fate::Refused("INTERNAL_ERROR")),
        (
            "a name of blanks",
            "   ",
            Some(7),
            Fate::Refused("INTERNAL_ERROR"),
        ),
    ];

    for (index, (case, metric_name, step, fate)) in cases.iter().enumerate() {
        let sibling_step = i32::try_from(index).expect("one step per case fits in an integer");
        let answer = send(
            &router,
            "PUT",
            "/BatchPutMetrics",
            &json!({
                "TrialComponentName": component,
                "MetricData": [
                    point(SIBLING, Some(sibling_step), f64::from(sibling_step)),
                    point(metric_name, *step, 1.5),
                ],
            }),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: a point's fate is reported inside a 200, got {} ({:?})",
            answer.status, answer.body
        );
        let errors = answer.body["Errors"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected Errors, got {:?}", answer.body));

        match fate {
            Fate::Ingested => {
                assert!(
                    errors.is_empty(),
                    "case {case:?}: a point within every modelled constraint is ingested, \
                     got {errors:?}"
                );
                assert!(
                    store_holds_series(&engine, component, metric_name),
                    "case {case:?}: the series key is the name as sent, got {:?}",
                    engine
                        .state::<MetricsState>()
                        .lock()
                        .components
                        .get(component)
                        .map(|metrics| metrics.series.keys().cloned().collect::<Vec<_>>()),
                );
                // A point written with a step reads back at that iteration; one written
                // without a step has no iteration to be bucketed by, so it is read back on
                // the timestamp axis instead.
                let (period, axis, expected_x) = match step {
                    Some(step) => (ITERATION_NUMBER, ITERATION_NUMBER, i64::from(*step)),
                    None => (ONE_HOUR, TIMESTAMP, T0_HOUR),
                };
                let read = read_series(&router, case, metric_name, component, period, axis).await;
                assert_eq!(
                    read,
                    (vec![expected_x], vec![1.5]),
                    "case {case:?}: the point reads back at the coordinate it states, \
                     got {read:?}"
                );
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
                    "case {case:?}: expected {code} at the offending point's index, \
                     got {errors:?}"
                );
                assert!(
                    !store_holds_series(&engine, component, metric_name),
                    "case {case:?}: a refused point stores nothing, yet a series exists \
                     for its name"
                );
            }
        }
    }

    // Every case's sibling point was ingested, so the shared series holds one point per
    // case at the step that case wrote.
    let count = i32::try_from(cases.len()).expect("a small case count");
    let steps: Vec<i64> = (0..count).map(i64::from).collect();
    let values: Vec<f64> = (0..count).map(f64::from).collect();
    let read = iteration_read(&router, "every sibling point", SIBLING, component).await;
    assert_eq!(
        read,
        (steps, values),
        "case \"every sibling point\": every batch's sibling is ingested whatever the point \
         beside it did, got {read:?}"
    );
}
