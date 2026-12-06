// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the REGION-level reading of Lambda's `ConcurrentExecutions` gauge,
//! read back where a client reads it: `GetMetricData` over the `AWS/Lambda` namespace, with
//! CloudWatch mounted beside Lambda on one engine.
//!
//! The rule under test: `ConcurrentExecutions` is published at BOTH of the levels AWS
//! publishes it at — dimensioned on one function, where it measures the executions that
//! function is processing, and with NO dimension at all, where it measures the executions
//! every function of the Region is processing together. So the dimensionless series is the sum
//! of what the Region's functions are processing at the sampled instant, whether or not each
//! of them reserves concurrency of its own, and it is therefore never below any one function's
//! own reading of the same instant; a Region processing nothing has no datapoint rather than a
//! zero.
//!
//! The rows differ along what the rule generalises over: how many functions the account holds,
//! how many executions each of them is processing (none, one, a burst), and whether a function
//! reserves concurrency — the last being what tells this series apart from
//! `UnreservedConcurrentExecutions`, which counts only the executions of the functions that
//! reserve nothing and is asserted beside it on the same sample.
//!
//! The executions a row is processing are seeded on the stored function records and the sample
//! is taken at a chosen instant through `publish_account_concurrency`, exactly as the sibling
//! account-metering suite drives them, so nothing here waits for a span to pass. The last test
//! drives the OTHER instant the gauge is observed at — the admission of a real invocation,
//! over the wire — because that is the observation a burst shorter than the sampler's cadence
//! is visible through at all.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::{
    publish_account_concurrency, ComAmazonawsLambdaAwsgirapiserviceState,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::account_allocated_concurrency::make_activation_due;
use crate::function_concurrency::{call, create_function, put_concurrency, REGION};
use crate::synchronous_invoke_run::package;

/// The namespace Lambda publishes its own metrics in, and the two series this suite reads,
/// written as AWS publishes them (the AWS Lambda metric reference: `ConcurrentExecutions`,
/// dimensioned by `FunctionName` and at the Region level with no dimension, and the
/// account-level `UnreservedConcurrentExecutions`) rather than as the crate's own constants.
const NAMESPACE: &str = "AWS/Lambda";
/// See [`NAMESPACE`].
const CONCURRENT_SERIES: &str = "ConcurrentExecutions";
/// See [`NAMESPACE`].
const UNRESERVED_SERIES: &str = "UnreservedConcurrentExecutions";
/// See [`NAMESPACE`].
const FUNCTION_DIMENSION: &str = "FunctionName";

/// The `StandardUnit` a concurrency is measured in: it is a count of executions.
const COUNT_UNIT: &str = "Count";

/// The `Period` every query reads at: the one-minute granularity these series are stored at.
const PERIOD_SECS: i64 = 60;

/// One minute, in the epoch seconds a stored datapoint is stamped with.
const MINUTE_SECS: u64 = 60;

/// How far back the sampled minute sits: far enough that the background sampler, which samples
/// at the CURRENT instant, cannot publish into the minute under test.
const SAMPLE_AGE: u64 = 5 * MINUTE_SECS;

/// The `X-Amz-Target` prefix of the CloudWatch service.
const CLOUDWATCH_TARGET_PREFIX: &str = "GraniteServiceVersion20100801";

/// Where `CreateFunction` and `Invoke` are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The module and attribute the deployment package below carries its handler as.
const HANDLER: &str = "lambda_function.lambda_handler";

/// The handler the invoked function runs: it answers at once, because what the last test
/// asserts is the observation the ADMISSION publishes and not how long a run lasts.
const SOURCE: &str = r#"
def lambda_handler(event, context):
    return {"ok": True}
"#;

/// Lambda and CloudWatch on one engine: the series Lambda publishes is CloudWatch's, so it is
/// read in-process through CloudWatch's own surface — the shape `core/router/src/lib.rs`
/// mounts them in.
fn emulator(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(engine)),
    );
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            Arc::clone(engine),
        ),
    );
    router
}

/// One CloudWatch call, over its awsJson1.0 surface.
async fn cloudwatch(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("monitoring.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("{CLOUDWATCH_TARGET_PREFIX}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=emulator-test-key/20260101/{REGION}/monitoring/\
                 aws4_request, SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One `MetricDataQuery` over one of the series above: `dimensions` is empty for the
/// Region-level series and carries the function for a per-function one.
fn query(id: &str, metric: &str, dimensions: Value) -> Value {
    json!({
        "Id": id,
        "MetricStat": {
            "Metric": {
                "Namespace": NAMESPACE,
                "MetricName": metric,
                "Dimensions": dimensions,
            },
            "Period": PERIOD_SECS,
            "Stat": "Maximum",
            "Unit": COUNT_UNIT,
        },
        "ReturnData": true,
    })
}

/// The values the result `id` carries, in the order the response listed them.
fn values_of(case: &str, body: &Value, id: &str) -> Vec<f64> {
    let results = body
        .get("MetricDataResults")
        .and_then(Value::as_array)
        .unwrap_or_else(|| {
            panic!("case {case:?}: GetMetricData must answer MetricDataResults, got {body}")
        });
    let result = results
        .iter()
        .find(|result| result.get("Id").and_then(Value::as_str) == Some(id))
        .unwrap_or_else(|| panic!("case {case:?}: no result for the query {id:?} in {body}"));
    result
        .get("Values")
        .and_then(Value::as_array)
        .map(|listed| listed.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default()
}

/// The greatest value the result `id` carries, or `None` for a result with no datapoint at all.
fn peak_of(case: &str, body: &Value, id: &str) -> Option<f64> {
    values_of(case, body, id)
        .into_iter()
        .fold(None, |held: Option<f64>, value| {
            Some(held.map_or(value, |peak: f64| peak.max(value)))
        })
}

/// Seed the executions the account is processing on one function: the state an invocation in
/// flight leaves on the stored record, which is what a sample of the gauge measures.
fn given_running(engine: &Arc<engine::InMemoryEngine>, case: &str, name: &str, running: i32) {
    let state = engine.state::<ComAmazonawsLambdaAwsgirapiserviceState>();
    let mut store = state.lock();
    let function = store
        .functions
        .get_mut(name)
        .unwrap_or_else(|| panic!("case {case:?}: the store must hold the function {name:?}"));
    function.concurrent_executions = running;
}

/// One function of a row: what it reserves, and what it is processing when the sample is taken.
struct Subject {
    name: &'static str,
    /// What `PutFunctionConcurrency` reserves, when the row reserves anything.
    reserved: Option<i64>,
    /// How many executions it is processing at the sampled instant.
    running: i32,
}

/// One row: the Region the sample is taken over.
struct Case {
    name: &'static str,
    subjects: &'static [Subject],
}

impl Case {
    /// What the Region-level series must report: every execution the Region's functions are
    /// processing, whether or not the function reserves concurrency of its own.
    fn region(&self) -> i32 {
        self.subjects.iter().map(|subject| subject.running).sum()
    }

    /// What `UnreservedConcurrentExecutions` must report over the same sample: only the
    /// executions of the functions that reserve nothing.
    fn unreserved(&self) -> i32 {
        self.subjects
            .iter()
            .filter(|subject| subject.reserved.is_none())
            .map(|subject| subject.running)
            .sum()
    }
}

/// The rows. Between them: a Region processing nothing, one function processing one execution,
/// one processing a burst, several processing at once, and a reserving function beside an
/// unreserved one — where the Region-level series and the unreserved pool disagree.
const CASES: &[Case] = &[
    Case {
        name: "a Region whose only function is idle",
        subjects: &[Subject {
            name: "region-idle",
            reserved: None,
            running: 0,
        }],
    },
    Case {
        name: "one function processing one execution",
        subjects: &[Subject {
            name: "region-single",
            reserved: None,
            running: 1,
        }],
    },
    Case {
        name: "one function processing a burst",
        subjects: &[Subject {
            name: "region-burst",
            reserved: None,
            running: 7,
        }],
    },
    Case {
        name: "several functions processing at once",
        subjects: &[
            Subject {
                name: "region-first",
                reserved: None,
                running: 2,
            },
            Subject {
                name: "region-second",
                reserved: None,
                running: 3,
            },
            Subject {
                name: "region-third",
                reserved: None,
                running: 0,
            },
        ],
    },
    Case {
        name: "a reserving function beside an unreserved one",
        subjects: &[
            Subject {
                name: "region-reserving",
                reserved: Some(5),
                running: 4,
            },
            Subject {
                name: "region-unreserved",
                reserved: None,
                running: 1,
            },
        ],
    },
];

/// RULE: one sample of the concurrency gauge publishes the Region-level (dimensionless)
/// `ConcurrentExecutions` beside the per-function one, and that reading is every execution the
/// Region's functions are processing — so it is never below any one of them.
#[tokio::test]
async fn the_region_level_concurrency_series_sums_every_functions_executions() {
    for case in CASES {
        let label = case.name;
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = emulator(&engine);
        for subject in case.subjects {
            create_function(&router, subject.name).await;
            make_activation_due(&engine);
            if let Some(reserved) = subject.reserved {
                let put = put_concurrency(&router, subject.name, reserved).await;
                assert_eq!(
                    put.status,
                    200,
                    "case {label:?}: reserving {reserved} on {:?} must succeed, got {} {}",
                    subject.name,
                    put.status,
                    put.text()
                );
            }
            if subject.running > 0 {
                given_running(&engine, label, subject.name, subject.running);
            }
        }

        let sampled = sampled_minute();
        publish_account_concurrency(
            &*engine,
            std::time::UNIX_EPOCH + Duration::from_secs(sampled + 1),
        );

        let mut queries = vec![
            query("region", CONCURRENT_SERIES, json!([])),
            query("unreserved", UNRESERVED_SERIES, json!([])),
        ];
        for (index, subject) in case.subjects.iter().enumerate() {
            queries.push(query(
                &format!("function{index}"),
                CONCURRENT_SERIES,
                json!([{ "Name": FUNCTION_DIMENSION, "Value": subject.name }]),
            ));
        }
        let (status, body) = cloudwatch(
            &router,
            "GetMetricData",
            &json!({
                "StartTime": sampled,
                "EndTime": sampled + MINUTE_SECS,
                "MetricDataQueries": queries,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {label:?}: GetMetricData answered {status} {body}"
        );

        let region = peak_of(label, &body, "region");
        let expected = case.region();
        if expected == 0 {
            assert_eq!(
                region, None,
                "case {label:?}: a Region processing nothing must have no Region-level \
                 datapoint, got {region:?} in {body}"
            );
        } else {
            assert_eq!(
                region,
                Some(f64::from(expected)),
                "case {label:?}: expected the Region-level ConcurrentExecutions {expected}, got \
                 {region:?} in {body}"
            );
        }
        // The Region-level reading is the whole Region's, so no function's own reading of the
        // same sample is above it.
        for (index, subject) in case.subjects.iter().enumerate() {
            let own = peak_of(label, &body, &format!("function{index}"));
            let expected_own = (subject.running > 0).then(|| f64::from(subject.running));
            assert_eq!(
                own, expected_own,
                "case {label:?}: expected {:?} to report {expected_own:?}, got {own:?} in {body}",
                subject.name
            );
            if let Some(own) = own {
                assert!(
                    region.is_some_and(|region| region >= own),
                    "case {label:?}: the Region-level reading {region:?} must not be below \
                     {:?}'s own {own}, in {body}",
                    subject.name
                );
            }
        }
        // The two dimensionless series are not the same quantity: a reserving function's
        // executions are the Region's and not the unreserved pool's.
        let unreserved = peak_of(label, &body, "unreserved").unwrap_or_default();
        assert_eq!(
            unreserved,
            f64::from(case.unreserved()),
            "case {label:?}: expected UnreservedConcurrentExecutions {}, got {unreserved} in \
             {body}",
            case.unreserved()
        );
    }
}

/// RULE: the gauge is observed where it RISES as well — the admission of an invocation — so a
/// Region whose execution is over inside one sampling interval still has a Region-level
/// datapoint for it, no lower than the function's own.
#[tokio::test]
async fn an_invocations_admission_publishes_the_region_level_reading() {
    let case = "one invocation of one function";
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = emulator(&engine);
    let name = "region-invoked";
    let created = call(
        &router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": HANDLER,
            "Timeout": 30,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD.encode(package(SOURCE)),
            },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: CreateFunction must succeed, got {} {}",
        created.status,
        created.text()
    );
    // The provisioning window the create documents is owed by the CLOCK, so the stored instant
    // is moved into the past rather than waited out.
    make_activation_due(&engine);

    let before = window_start();
    let invoked = call(
        &router,
        "POST",
        &format!("{FUNCTIONS_URI}/{name}/invocations"),
        &json!({}),
    )
    .await;
    assert_eq!(
        invoked.status,
        200,
        "case {case:?}: Invoke must succeed, got {} {}",
        invoked.status,
        invoked.text()
    );

    let (status, body) = cloudwatch(
        &router,
        "GetMetricData",
        &json!({
            "StartTime": before,
            "EndTime": before + 10 * MINUTE_SECS,
            "MetricDataQueries": [
                query("region", CONCURRENT_SERIES, json!([])),
                query(
                    "function",
                    CONCURRENT_SERIES,
                    json!([{ "Name": FUNCTION_DIMENSION, "Value": name }]),
                ),
            ],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetMetricData answered {status} {body}"
    );
    let region = peak_of(case, &body, "region");
    let own = peak_of(case, &body, "function");
    assert!(
        own.is_some_and(|own| own >= 1.0),
        "case {case:?}: an invoked function must report its own ConcurrentExecutions, got \
         {own:?} in {body}"
    );
    assert!(
        region.is_some_and(|region| region >= 1.0),
        "case {case:?}: the Region-level ConcurrentExecutions must reach at least 1, got \
         {region:?} in {body}"
    );
    assert!(
        region >= own,
        "case {case:?}: the Region-level reading {region:?} must not be below the function's \
         own {own:?}, in {body}"
    );
}

/// A minute-aligned instant [`SAMPLE_AGE`] in the past, as epoch seconds: aligned so the one
/// minute the queries read is exactly the minute the sample was published into, and in the past
/// so the background sampler cannot publish into it.
fn sampled_minute() -> u64 {
    now_secs() / MINUTE_SECS * MINUTE_SECS - SAMPLE_AGE
}

/// The minute-aligned instant the invoked row's window opens at: one minute back, so the
/// datapoint the admission publishes at the current instant lies inside it.
fn window_start() -> u64 {
    now_secs() / MINUTE_SECS * MINUTE_SECS - MINUTE_SECS
}

/// This host's clock, in the epoch seconds a stored datapoint is stamped with.
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs()
}
