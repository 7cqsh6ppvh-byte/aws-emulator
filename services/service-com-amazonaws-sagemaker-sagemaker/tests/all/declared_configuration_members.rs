// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for the rule a read of a configured resource follows: every
//! modelled member of the resource is reported from what the create declared, and a
//! member no create declared is reported by nobody.
//!
//! The members exercised here are the ones the current model declares and the handlers
//! had no value for: an endpoint configuration's CloudWatch tracing configuration (which
//! the endpoint serving that configuration reports too), and an MLflow app's
//! fine-grained access control configuration.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, on the
//! harness `tests/all/inference_deployment_lifecycle.rs` owns, so what these tests
//! exercise is what a real SDK client gets.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::inference_deployment_lifecycle::{primary_container, str_field, Emulator};
use crate::mlflow_app_lifecycle::ROLE;

/// How long an endpoint is polled for before a case fails, and how often it is looked at.
/// What is waited for is the CONDITION, re-read in a loop, so a loaded host cannot fail a
/// case the clock would have served; the budget is far longer than any span this state
/// gives a deployment.
const SETTLE_DEADLINE: Duration = Duration::from_secs(180);
const SETTLE_POLL: Duration = Duration::from_millis(20);

/// The model the variants of this suite host.
const MODEL: &str = "tracing-model";

/// `SamplingPercentage`'s published bounds, which `TracingConfig$InitialSamplingPercentage`
/// targets: `@range(0..100)` (smithy_query shape=SamplingPercentage).
const SAMPLING_FLOOR: i64 = 0;
const SAMPLING_CEILING: i64 = 100;

/// `AccessControlStatus`'s members, from
/// `smithy_query(query="shape",shape="AccessControlStatus")`.
const ACCESS_CONTROL_STATUSES: [&str; 2] = ["ENABLED", "DISABLED"];

/// The tracing configurations a row of this rule declares, differing along what the rule
/// generalises over: whether one is declared at all, the required boolean's value, where
/// the sampling percentage sits in its modelled range (both published bounds and a value
/// between them), and whether the optional payload-delivery members are carried.
fn tracing_rows() -> Vec<(&'static str, Option<Value>)> {
    vec![
        ("no-tracing-configuration", None),
        (
            "tracing-off-at-the-sampling-floor",
            Some(json!({
                "EnableTracing": false,
                "InitialSamplingPercentage": SAMPLING_FLOOR,
            })),
        ),
        (
            "tracing-on-between-the-sampling-bounds",
            Some(json!({
                "EnableTracing": true,
                "InitialSamplingPercentage": 37,
            })),
        ),
        (
            "tracing-on-at-the-sampling-ceiling",
            Some(json!({
                "EnableTracing": true,
                "InitialSamplingPercentage": SAMPLING_CEILING,
            })),
        ),
        (
            "tracing-on-with-large-payload-delivery",
            Some(json!({
                "EnableTracing": true,
                "InitialSamplingPercentage": 10,
                "LargePayloadDeliveryS3Uri": "s3://traces/large-payloads/",
                "KmsKeyId": "alias/trace-key",
            })),
        ),
        (
            "tracing-off-with-payload-delivery-but-no-key",
            Some(json!({
                "EnableTracing": false,
                "InitialSamplingPercentage": SAMPLING_CEILING,
                "LargePayloadDeliveryS3Uri": "https://traces.example/large/",
            })),
        ),
    ]
}

/// One production variant hosting [`MODEL`].
fn variant() -> Value {
    json!({
        "VariantName": "AllTraffic",
        "ModelName": MODEL,
        "InitialInstanceCount": 1,
        "InstanceType": "ml.m5.large",
    })
}

/// Register [`MODEL`], so a configuration naming it is admitted.
async fn given_model(emulator: &Emulator) {
    emulator
        .ok(
            "CreateModel",
            &json!({ "ModelName": MODEL, "PrimaryContainer": primary_container("demo:1") }),
        )
        .await;
}

/// Create the configuration `name`, with the tracing configuration `tracing` when one is
/// declared.
async fn given_config(emulator: &Emulator, name: &str, tracing: Option<&Value>) {
    let mut body = json!({
        "EndpointConfigName": name,
        "ProductionVariants": [variant()],
    });
    if let Some(tracing) = tracing {
        body["TracingConfig"] = tracing.clone();
    }
    emulator.ok("CreateEndpointConfig", &body).await;
}

/// Read `endpoint` until it reports `InService`, answering that reading — the wait is on
/// the CONDITION, never on a span, so a slow host cannot fail a case the clock would serve.
async fn serving(emulator: &Emulator, case: &str, endpoint: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let body = json!({ "EndpointName": endpoint });
    loop {
        let read = emulator.ok("DescribeEndpoint", &body).await;
        if str_field(&read, "EndpointStatus") == "InService" {
            return read;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the endpoint never reached InService; last read {read}"
        );
        tokio::time::sleep(SETTLE_POLL).await;
    }
}

/// RULE: an endpoint configuration reports the tracing configuration its create declared,
/// member for member, and a configuration whose create declared none reports none at all
/// ("If you don't specify `TracingConfig`, tracing is disabled").
#[tokio::test]
async fn an_endpoint_configuration_reports_the_tracing_configuration_its_create_declared() {
    let emulator = Emulator::new();
    given_model(&emulator).await;

    for (index, (case, tracing)) in tracing_rows().into_iter().enumerate() {
        // The resource names are indexed rather than spelled out of the case label:
        // `EndpointConfigName` is modelled `len 0..63`.
        let config = format!("tracing-config-{index}");
        given_config(&emulator, &config, tracing.as_ref()).await;

        let described = emulator
            .ok(
                "DescribeEndpointConfig",
                &json!({ "EndpointConfigName": config }),
            )
            .await;
        assert_eq!(
            described.get("TracingConfig").cloned(),
            tracing,
            "case {case:?}: expected TracingConfig {tracing:?}, got {described:?}"
        );
    }
}

/// RULE: an endpoint reports the tracing configuration of the configuration it is
/// serving — the one that configuration declared, or none when it declared none.
#[tokio::test]
async fn an_endpoint_reports_the_tracing_configuration_of_the_configuration_it_serves() {
    let emulator = Emulator::new();
    given_model(&emulator).await;

    for (index, (case, tracing)) in tracing_rows().into_iter().enumerate() {
        let config = format!("served-tracing-config-{index}");
        let endpoint = format!("served-tracing-{index}");
        given_config(&emulator, &config, tracing.as_ref()).await;
        emulator
            .ok(
                "CreateEndpoint",
                &json!({ "EndpointName": endpoint, "EndpointConfigName": config }),
            )
            .await;

        let described = serving(&emulator, case, &endpoint).await;
        assert_eq!(
            described.get("TracingConfig").cloned(),
            tracing,
            "case {case:?}: expected TracingConfig {tracing:?}, got {described:?}"
        );
    }
}

/// RULE: an endpoint whose deployment swapped in another configuration reports THAT
/// configuration's tracing configuration once the deployment is serving, and the one it
/// was created with until then.
#[tokio::test]
async fn a_deployment_swaps_in_the_tracing_configuration_of_the_configuration_it_deploys() {
    let emulator = Emulator::new();
    given_model(&emulator).await;

    // Rows pair what the endpoint starts on with what a deployment moves it to, so the
    // rule is exercised in both directions: declared -> declared, declared -> none, and
    // none -> declared.
    let declared = json!({ "EnableTracing": true, "InitialSamplingPercentage": 5 });
    let other = json!({
        "EnableTracing": false,
        "InitialSamplingPercentage": SAMPLING_CEILING,
        "LargePayloadDeliveryS3Uri": "s3://traces/updated/",
    });
    let rows: Vec<(&str, Option<Value>, Option<Value>)> = vec![
        ("declared-to-another", Some(declared.clone()), Some(other)),
        ("declared-to-none", Some(declared.clone()), None),
        ("none-to-declared", None, Some(declared)),
    ];

    for (index, (case, before, after)) in rows.into_iter().enumerate() {
        let first = format!("swap-first-{index}");
        let second = format!("swap-second-{index}");
        let endpoint = format!("swap-{index}");
        given_config(&emulator, &first, before.as_ref()).await;
        given_config(&emulator, &second, after.as_ref()).await;
        emulator
            .ok(
                "CreateEndpoint",
                &json!({ "EndpointName": endpoint, "EndpointConfigName": first }),
            )
            .await;
        let serving_first = serving(&emulator, case, &endpoint).await;
        assert_eq!(
            serving_first.get("TracingConfig").cloned(),
            before,
            "case {case:?}: before the deployment the endpoint reports its own \
             configuration's TracingConfig {before:?}, got {serving_first:?}"
        );

        emulator
            .ok(
                "UpdateEndpoint",
                &json!({ "EndpointName": endpoint, "EndpointConfigName": second }),
            )
            .await;
        let serving_second = serving(&emulator, case, &endpoint).await;
        assert_eq!(
            serving_second.get("TracingConfig").cloned(),
            after,
            "case {case:?}: once the deployment is serving the endpoint reports the \
             deployed configuration's TracingConfig {after:?}, got {serving_second:?}"
        );
    }
}

/// RULE: an MLflow app reports the fine-grained access control configuration its create
/// declared, member for member, and an app whose create declared none reports none at all
/// ("If you don't specify this parameter, the app doesn't use FGAC").
#[tokio::test]
async fn an_mlflow_app_reports_the_access_control_configuration_its_create_declared() {
    let emulator = Emulator::new();

    // Rows differ along what the rule generalises over: whether a configuration is
    // declared, which member of the modelled enum its status carries, whether the admin
    // principal is named, and a configuration carrying the principal alone.
    let mut rows: Vec<(String, Option<Value>)> = vec![("no-access-control".to_string(), None)];
    for status in ACCESS_CONTROL_STATUSES {
        rows.push((format!("status-{status}"), Some(json!({ "Status": status }))));
        rows.push((
            format!("status-{status}-with-admin-principal"),
            Some(json!({ "Status": status, "AdminPrincipalArn": ROLE })),
        ));
    }
    rows.push((
        "admin-principal-only".to_string(),
        Some(json!({ "AdminPrincipalArn": ROLE })),
    ));

    for (case, access_control) in rows {
        let mut body = json!({
            "Name": "access-control-probe",
            "ArtifactStoreUri": "s3://mlflow-artifacts/access-control/",
            "RoleArn": ROLE,
        });
        if let Some(access_control) = access_control.as_ref() {
            body["AccessControlConfiguration"] = access_control.clone();
        }
        let created = emulator.ok("CreateMlflowApp", &body).await;
        let arn = str_field(&created, "Arn");

        let described = emulator
            .ok("DescribeMlflowApp", &json!({ "Arn": arn.clone() }))
            .await;
        assert_eq!(
            described.get("AccessControlConfiguration").cloned(),
            access_control,
            "case {case:?}: expected AccessControlConfiguration {access_control:?}, \
             got {described:?}"
        );

        // A second read answers the same thing: the member is stored, not resolved per
        // read.
        let again = emulator.ok("DescribeMlflowApp", &json!({ "Arn": arn })).await;
        assert_eq!(
            again.get("AccessControlConfiguration").cloned(),
            access_control,
            "case {case:?}: a repeated read must report the same \
             AccessControlConfiguration, got {again:?}"
        );
    }
}
