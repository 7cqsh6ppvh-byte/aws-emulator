// SPDX-License-Identifier: CC0-1.0

//! Which trial component a `BatchGetMetrics` reference resolves to, over the whole class of
//! names a series can be held under.
//!
//! RULE: a resource reference resolves to the ARN's resource IDENTIFIER — the whole
//! resource field past the type it names, every separator inside the identifier included —
//! so the series a point sits in is addressed by the ARN of the name that series is held
//! under, whatever that name carries, and no accepted point is written where no reference
//! resolves to it.
//!
//! The resolution is the READ side's rule, so it has to hold for every name the store can
//! hold a series under — wider than the names `BatchPutMetrics` ingests, which are the ones
//! `ExperimentEntityName`'s modelled grammar admits (pinned in
//! `modelled_input_constraints.rs`). A row whose name that grammar admits is therefore
//! written through the wire path, and a row whose name it does not is written into the shared
//! store directly.
//!
//! The suite drives the real wire path (`MultiServiceRouter::dispatch` with a restJson1
//! request) and reads each series back through `BatchGetMetrics`, and inspects the shared
//! store to confirm the key is the name as written.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::state::MetricDatum;
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::ComAmazonawsSagemakermetricsSagemakermetricsserviceState as MetricsState;
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The epoch second every point in this suite is written at.
const T0: i64 = 1_700_000_000;

/// The `Period`/`XAxisType` pair that keys a read to the iteration axis, so one point per
/// series reads back at the step it was written with.
const ITERATION_NUMBER: &str = "IterationNumber";

/// The metric every series in this suite holds, a name being an opaque key.
const METRIC: &str = "loss";

/// The ARN segment the SageMaker control plane addresses a trial component by, as the
/// modelled `TrialComponentArn` pattern spells it
/// (`^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:experiment-trial-component/`).
const TRIAL_COMPONENT: &str = "experiment-trial-component";

/// One emulator with this service mounted on a single shared engine, exactly as the router
/// mounts it in production, plus that engine — the store is read directly where the series
/// key itself is what a case pins.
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

/// The ARN that addresses the resource of type `resource_type` identified by `identifier`.
fn arn(resource_type: &str, identifier: &str) -> String {
    format!("arn:aws:sagemaker:us-east-1:123456789012:{resource_type}/{identifier}")
}

/// Ingest one point into `component`'s [`METRIC`] series and assert the whole batch was
/// accepted.
async fn put(router: &MultiServiceRouter, case: &str, component: &str, step: i32, value: f64) {
    let (status, body) = send(
        router,
        "PUT",
        "/BatchPutMetrics",
        &json!({
            "TrialComponentName": component,
            "MetricData": [{
                "MetricName": METRIC,
                "Timestamp": T0,
                "Step": step,
                "Value": value,
            }],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the ingest must be served, got {status} ({body:?})"
    );
    assert_eq!(
        body["Errors"].as_array().map(Vec::len),
        Some(0),
        "case {case:?}: the point must be ingested, got {body:?}"
    );
}

/// Write one point into `component`'s [`METRIC`] series directly in the shared store, for a
/// name `BatchPutMetrics` does not ingest: `ExperimentEntityName`'s modelled grammar admits
/// no such name, so the series it holds can only be put there through the store's own API —
/// which is what the read side has to resolve a reference against all the same.
fn seed(engine: &engine::InMemoryEngine, case: &str, component: &str, step: i32, value: f64) {
    engine
        .state::<MetricsState>()
        .lock()
        .record(
            component,
            METRIC,
            MetricDatum {
                epoch_second: T0,
                subsec_millis: 0,
                step: Some(step),
                value,
            },
        )
        .unwrap_or_else(|rejection| {
            panic!("case {case:?}: the store must hold the seeded point, got {rejection:?}")
        });
}

/// The `(XAxisValues, MetricValues)` a query against `resource_arn` answers with, each as
/// the list the response carried — empty lists for a reference that resolves to a series the
/// store holds no point in.
async fn read(router: &MultiServiceRouter, case: &str, resource_arn: &str) -> (Vec<i64>, Vec<f64>) {
    let (status, body) = send(
        router,
        "POST",
        "/BatchGetMetrics",
        &json!({ "MetricQueries": [{
            "MetricName": METRIC,
            "ResourceArn": resource_arn,
            "MetricStat": "Last",
            "Period": ITERATION_NUMBER,
            "XAxisType": ITERATION_NUMBER,
        }] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the read-back must be served, got {status} ({body:?})"
    );
    let result = &body["MetricQueryResults"][0];
    assert_eq!(
        result["Status"].as_str(),
        Some("Complete"),
        "case {case:?}: a reference the expression accepts is answered, got {result:?}"
    );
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
        .unwrap_or_else(|| panic!("case {case:?}: an answered query carries MetricValues: {result:?}"))
        .iter()
        .map(|value| {
            value.as_f64().unwrap_or_else(|| {
                panic!("case {case:?}: MetricValues entries are doubles: {result:?}")
            })
        })
        .collect();
    (x_axis_values, metric_values)
}

/// Whether the store holds a series for EXACTLY `component`.
fn store_holds_component(engine: &engine::InMemoryEngine, component: &str) -> bool {
    engine
        .state::<MetricsState>()
        .lock()
        .components
        .contains_key(component)
}

/// RULE: the trial component a reference resolves to is the ARN's whole resource identifier,
/// so a point sitting in any name's series is read back by the trial-component ARN of that
/// name — a name carrying path separators, blanks, colons or characters outside ASCII
/// included.
#[tokio::test]
async fn a_stored_name_is_addressed_by_the_arn_identifier_of_that_name() {
    let (router, engine) = emulator_with_engine();

    // case, the name the series is held under, whether `BatchPutMetrics` ingests under it —
    // one row per form a name can take. Only the first is a name
    // `ExperimentEntityName`'s modelled `^[a-z0-9](-*[a-z0-9]){0,119}$` admits; every other
    // row is a name the store can hold and the ingest path refuses
    // (`modelled_input_constraints.rs`), so it is written into the store directly and the
    // RESOLUTION of its reference is what this suite pins.
    let past_the_modelled_length = "tcp-0123456789-0123456789-0123456789-0123456789-0123456789-0123456789-0123456789-0123456789-0123456789-0123456789-0123456789-0123456789";
    let cases: Vec<(&str, &str, bool)> = vec![
        (
            "a lowercase name within the modelled pattern",
            "tc-plain",
            true,
        ),
        ("one path separator", "tcx/sub", false),
        ("two path separators", "tcy/sub/deep", false),
        ("a trailing path separator", "tcz/", false),
        ("a leading path separator", "/tcw", false),
        ("only a path separator", "/", false),
        ("a colon", "tcv:sub", false),
        ("a colon and a path separator", "tcu:sub/leaf", false),
        ("blanks inside the name", "tct sub", false),
        ("blanks around the name", "  tcs  ", false),
        ("uppercase letters and a separator", "TCR/Sub", false),
        ("characters outside ASCII", "\u{640d}\u{5931}/tcq", false),
        (
            "a name past the modelled maximum length",
            past_the_modelled_length,
            false,
        ),
    ];

    for (index, (case, component, ingested)) in cases.iter().enumerate() {
        let step = i32::try_from(index).expect("one step per case fits in an integer");
        let value = f64::from(step) + 0.5;
        if *ingested {
            put(&router, case, component, step, value).await;
        } else {
            seed(&engine, case, component, step, value);
        }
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

        let reference = arn(TRIAL_COMPONENT, component);
        let actual = read(&router, case, &reference).await;
        assert_eq!(
            actual,
            (vec![i64::from(step)], vec![value]),
            "case {case:?}: the ARN of the name as written reads the point, got {actual:?}"
        );
    }
}

/// RULE: the identifier is the whole remainder of the resource field, so two names that
/// share a trailing segment are two series and each ARN reads its own.
#[tokio::test]
async fn names_sharing_a_trailing_segment_are_distinct_series() {
    let (router, engine) = emulator_with_engine();

    // (case, the name the series is held under, the step and value its one point carries).
    // A nested name is one `ExperimentEntityName`'s modelled grammar does not admit, so
    // every row is written into the store directly ([`seed`]).
    let rows: Vec<(&str, &str, i32, f64)> = vec![
        ("the nested name", "run-1/child", 0, 1.5),
        ("the trailing segment on its own", "child", 1, 2.5),
        ("another nesting of the same segment", "run-2/child", 2, 3.5),
        ("a deeper nesting", "run-1/child/grandchild", 3, 4.5),
    ];
    for (case, component, step, value) in &rows {
        seed(&engine, case, component, *step, *value);
    }
    for (case, component, step, value) in &rows {
        let actual = read(&router, case, &arn(TRIAL_COMPONENT, component)).await;
        assert_eq!(
            actual,
            (vec![i64::from(*step)], vec![*value]),
            "case {case:?}: each name is its own series, got {actual:?}"
        );
    }

    // A name nothing was written under resolves to a series with no point in it, which is
    // an empty answer rather than another name's points.
    for (case, unwritten) in [
        ("a sibling nesting", "run-3/child"),
        ("a prefix of a nested name", "run-1"),
        ("a nesting of a top-level name", "child/run-1"),
    ] {
        let actual = read(&router, case, &arn(TRIAL_COMPONENT, unwritten)).await;
        assert_eq!(
            actual,
            (Vec::new(), Vec::new()),
            "case {case:?}: a name nothing was written under selects nothing, got {actual:?}"
        );
    }
}

/// RULE: the identifier is read past whichever resource type the reference names — the
/// member is modelled as any SageMaker resource reference
/// (`smithy_query(query="shape",shape="SageMakerResourceArn")`), so the type does not change
/// which identifier the ARN carries.
#[tokio::test]
async fn the_identifier_is_read_past_whichever_resource_type_the_reference_names() {
    let (router, engine) = emulator_with_engine();
    let component = "tc-any-type/sub";
    seed(&engine, "the seeded series", component, 7, 8.5);

    // One row per resource type a SageMaker ARN can name, the identifier being the same.
    for resource_type in [TRIAL_COMPONENT, "training-job", "processing-job", "pipeline"] {
        let reference = arn(resource_type, component);
        let actual = read(&router, resource_type, &reference).await;
        assert_eq!(
            actual,
            (vec![7], vec![8.5]),
            "case {resource_type:?}: the identifier past the type is the series key, got {actual:?}"
        );
    }
}
