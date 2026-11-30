// SPDX-License-Identifier: CC0-1.0

//! Inference Recommender BENCHMARKS the endpoint a client already owns, and the capacity
//! recommendation that follows from it: the documented flow of
//! `CreateInferenceRecommendationsJob` -> `DescribeInferenceRecommendationsJob` ->
//! `GetScalingConfigurationRecommendation`, driven over the wire against the services that
//! hold every resource it names.
//!
//! The rules under test:
//!
//! * RULE ONE — the job's load test is over by the time its create answers, so the FIRST
//!   `DescribeInferenceRecommendationsJob` after the create reports a terminal
//!   `RecommendationJobStatus` member (`COMPLETED`, or `FAILED` carrying a `FailureReason`)
//!   and a client polling until the status settles terminates on its first probe. A
//!   `COMPLETED` job reports one `InferenceRecommendations` entry per endpoint it tested, and
//!   the ones its `InputConfig.Endpoints` named — "existing customer endpoints on which to run
//!   an Inference Recommender job" — are the ones `EndpointPerformances` reports, each under
//!   `EndpointInfo.EndpointName`.
//! * RULE TWO — `GetScalingConfigurationRecommendation` answers for a recommendation of that
//!   job: it echoes the job name and the endpoint it was asked about and returns a
//!   `DynamicScalingConfiguration` whose bounds are ordered (`MinCapacity` >= 1,
//!   `MaxCapacity` >= `MinCapacity`), whatever utilisation and anticipated traffic the request
//!   names; an endpoint no recommendation of that job carries is the modelled
//!   `ResourceNotFound`.
//! * RULE THREE — the execution role the flow is built from carries the full-access policy AWS
//!   publishes for Amazon SageMaker, so `AttachRolePolicy` for that published ARN is served.
//!
//! Only a cross-service suite can ask this: the flow spans the same services over ONE engine
//! that `core/router/src/lib.rs` mounts — IAM for the execution role and its attached
//! policy, Amazon S3 for the training data and the model artifact the benchmark invokes, and
//! the SageMaker control plane to train, deploy, benchmark and recommend. The harness (the
//! emulator, the request builders, the role and the poll-until-settled reading) is the one
//! [`crate::sagemaker_endpoint_serves_a_trained_model`] owns, so this suite stands the flow up
//! the way the serving suites do.
//!
//! The rows differ along what RULE ONE and RULE TWO generalise over: WHICH endpoint of the
//! account is put under test and how the job names the model behind it (through `ModelName`,
//! or through the endpoint alone — `InputConfig.Endpoints` is modelled `length 0..1`, so one
//! job puts at most one existing endpoint under test), whether the job names an existing
//! endpoint at all (a job that names none benchmarks an endpoint of its own instead), how the
//! recommendation is picked (`EndpointName`, `RecommendationId`), and the utilisation and
//! anticipated traffic the scaling request names.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::sagemaker_endpoint_serves_a_trained_model::{
    control, control_ok, deploy, emulator, given_bucket, given_object, given_role, iam, image,
    settled, ACCOUNT, BUCKET,
};

/// The full-access policy AWS publishes for Amazon SageMaker, which is what a client attaches
/// to the execution role it builds for this flow.
///
/// SOURCE: the AWS Managed Policy Reference entry for `AmazonSageMakerFullAccess`, published
/// at the account root.
const SAGEMAKER_FULL_ACCESS: &str = "arn:aws:iam::aws:policy/AmazonSageMakerFullAccess";

/// The role name [`given_role`] holds the execution role under.
const ROLE_NAME: &str = "sagemaker-serving-role";

/// `RecommendationJobStatus`'s terminal members
/// (`smithy_query(query="shape",shape="RecommendationJobStatus")`): the set a client polls
/// until, so a status outside it is a job a poller would still be waiting on.
const TERMINAL_STATUSES: [&str; 3] = ["COMPLETED", "FAILED", "STOPPED"];

/// How many feature columns the model under test is fitted on.
const FEATURES: usize = 3;

/// Comma-separated training records: `rows` records whose first column is the target and whose
/// remaining `features` columns are the features, the target a linear function of them.
fn training_data(rows: usize, features: usize) -> String {
    (0..rows)
        .map(|row| {
            let values: Vec<f64> = (0..features)
                .map(|column| (row + column + 1) as f64)
                .collect();
            let target: f64 = 3.0 + values.iter().sum::<f64>();
            let mut record = vec![format!("{target}")];
            record.extend(values.iter().map(|value| format!("{value}")));
            format!("{}\n", record.join(","))
        })
        .collect()
}

/// Train `name` on `features` feature columns and answer the artifact the completed run wrote,
/// which is the model the benchmark below invokes.
async fn trained_artifact(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    features: usize,
) -> String {
    let role_arn = format!("arn:aws:iam::{ACCOUNT}:role/{ROLE_NAME}");
    let key = format!("{name}/train.csv");
    given_object(router, &key, &training_data(40, features)).await;
    control_ok(
        router,
        "CreateTrainingJob",
        &json!({
            "TrainingJobName": name,
            "AlgorithmSpecification": {
                "TrainingImage": image(),
                "TrainingInputMode": "File",
            },
            "RoleArn": role_arn,
            "InputDataConfig": [{
                "ChannelName": "train",
                "DataSource": {
                    "S3DataSource": {
                        "S3DataType": "S3Prefix",
                        "S3Uri": format!("s3://{BUCKET}/{key}"),
                    },
                },
                "ContentType": "text/csv",
            }],
            "OutputDataConfig": { "S3OutputPath": format!("s3://{BUCKET}/{name}/out/") },
            "ResourceConfig": {
                "InstanceType": "ml.m5.large",
                "InstanceCount": 1,
                "VolumeSizeInGB": 10,
            },
            "StoppingCondition": { "MaxRuntimeInSeconds": 3600 },
        }),
    )
    .await;
    let trained = settled(
        router,
        case,
        "DescribeTrainingJob",
        &json!({ "TrainingJobName": name }),
        "TrainingJobStatus",
        "Completed",
    )
    .await;
    trained
        .pointer("/ModelArtifacts/S3ModelArtifacts")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the completed job names no artifact: {trained}"))
        .to_string()
}

/// The `InputConfig.ContainerConfig` a Default job carries: the zoo row the model under test
/// belongs to and the content types its container reads, as
/// `RecommendationJobContainerConfig` declares them.
fn container_config() -> Value {
    json!({
        "Domain": "MACHINE_LEARNING",
        "Task": "CLASSIFICATION",
        "Framework": "XGBOOST",
        "FrameworkVersion": "1.5-1",
        "NearestModelName": "xgboost",
        "PayloadConfig": { "SupportedContentTypes": ["text/csv"] },
        "SupportedResponseMIMETypes": ["text/csv"],
        "SupportedInstanceTypes": ["ml.m5.large"],
        "SupportedEndpointType": "RealTime",
    })
}

/// Accept one Default recommendation job over `endpoints` (the existing endpoints it puts
/// under test) and the model `model`, and answer the FIRST read of it — the one a client's
/// poll loop makes.
async fn benchmarked(
    router: &MultiServiceRouter,
    case: &str,
    job_name: &str,
    model: Option<&str>,
    endpoints: &[&str],
) -> Value {
    let mut input_config = json!({ "ContainerConfig": container_config() });
    if let Some(model) = model {
        input_config["ModelName"] = json!(model);
    }
    if !endpoints.is_empty() {
        input_config["Endpoints"] = Value::Array(
            endpoints
                .iter()
                .map(|endpoint| json!({ "EndpointName": endpoint }))
                .collect(),
        );
    }
    control_ok(
        router,
        "CreateInferenceRecommendationsJob",
        &json!({
            "JobName": job_name,
            "JobType": "Default",
            "RoleArn": format!("arn:aws:iam::{ACCOUNT}:role/{ROLE_NAME}"),
            "InputConfig": input_config,
        }),
    )
    .await;
    let (status, described) = control(
        router,
        "DescribeInferenceRecommendationsJob",
        &json!({ "JobName": job_name }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the first read of the job must be served, got {status} with {described}"
    );
    described
}

/// The `Status` a read reports.
fn status_of(read: &Value) -> String {
    read.get("Status")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The endpoint names `EndpointPerformances` reports, in the order the read answered them.
fn performed_endpoints(read: &Value) -> Vec<String> {
    read.get("EndpointPerformances")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    entry
                        .pointer("/EndpointInfo/EndpointName")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The endpoint names `InferenceRecommendations` reports, each with the recommendation id that
/// carries it.
fn recommended(read: &Value) -> Vec<(String, String)> {
    read.get("InferenceRecommendations")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    let endpoint = entry
                        .pointer("/EndpointConfiguration/EndpointName")
                        .and_then(Value::as_str)?;
                    let id = entry.get("RecommendationId").and_then(Value::as_str)?;
                    Some((endpoint.to_string(), id.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Assert the capacity bounds of a scaling recommendation are ordered and name the job and the
/// endpoint the request asked about.
fn assert_scaling(case: &str, answered: &Value, job_name: &str, endpoint: &str) {
    assert_eq!(
        answered
            .get("InferenceRecommendationsJobName")
            .and_then(Value::as_str),
        Some(job_name),
        "case {case:?}: the answer must echo the job it was asked about, got {answered}"
    );
    assert_eq!(
        answered.get("EndpointName").and_then(Value::as_str),
        Some(endpoint),
        "case {case:?}: the answer must echo the endpoint it was asked about, got {answered}"
    );
    let min = answered
        .pointer("/DynamicScalingConfiguration/MinCapacity")
        .and_then(Value::as_i64);
    let max = answered
        .pointer("/DynamicScalingConfiguration/MaxCapacity")
        .and_then(Value::as_i64);
    assert!(
        min.is_some_and(|min| min >= 1),
        "case {case:?}: MinCapacity must be at least one instance, got {min:?} in {answered}"
    );
    assert!(
        max.is_some_and(|max| min.is_some_and(|min| max >= min)),
        "case {case:?}: MaxCapacity must not be below MinCapacity, got {max:?} and {min:?} in \
         {answered}"
    );
}

/// One `GetScalingConfigurationRecommendation` call.
async fn scaling(
    router: &MultiServiceRouter,
    job_name: &str,
    picked_by: &Value,
    extra: &Value,
) -> (u16, Value) {
    let mut body = json!({ "InferenceRecommendationsJobName": job_name });
    for (key, value) in picked_by
        .as_object()
        .into_iter()
        .chain(extra.as_object())
        .flatten()
    {
        body[key] = value.clone();
    }
    control(router, "GetScalingConfigurationRecommendation", &body).await
}

/// RULE ONE and RULE TWO over the endpoints one job puts under test, and RULE THREE for the
/// role the flow is built from: a client that trains a model, deploys it, benchmarks its own
/// endpoints and asks for their scaling bounds is answered at every step, and its poll over
/// `DescribeInferenceRecommendationsJob` terminates on its first probe.
#[tokio::test]
async fn a_benchmark_of_user_owned_endpoints_settles_and_recommends_their_scaling() {
    let router = emulator();
    given_bucket(&router).await;
    let role_arn = given_role(&router).await;
    assert_eq!(
        role_arn,
        format!("arn:aws:iam::{ACCOUNT}:role/{ROLE_NAME}"),
        "the execution role must be the one this suite builds its requests from"
    );
    // RULE THREE: the published SageMaker full-access policy is what a SageMaker execution
    // role carries, so attaching it to that role is served.
    iam(
        &router,
        "AttachRolePolicy",
        &[("RoleName", ROLE_NAME), ("PolicyArn", SAGEMAKER_FULL_ACCESS)],
    )
    .await;

    // ONE trained artifact, deployed behind two endpoints of this account, so the rows below
    // differ in the endpoints under test rather than in the model under test.
    let artifact = trained_artifact(&router, "setup", "recommended-run", FEATURES).await;
    for (model, endpoint) in [("ranker-a", "endpoint-a"), ("ranker-b", "endpoint-b")] {
        deploy(
            &router,
            "setup",
            model,
            endpoint,
            "primary",
            Some(&artifact),
        )
        .await;
    }

    // Rows differ along which endpoint of the account is under test and how the job names the
    // model behind it.
    let rows: [(&str, &str, Option<&str>, &[&str]); 2] = [
        (
            "the endpoint and its model named",
            "job-one",
            Some("ranker-a"),
            &["endpoint-a"],
        ),
        (
            "only the endpoint named",
            "job-two",
            None,
            &["endpoint-b"],
        ),
    ];
    for (case, job_name, model, endpoints) in rows {
        let read = benchmarked(&router, case, job_name, model, endpoints).await;
        let status = status_of(&read);
        assert!(
            TERMINAL_STATUSES.contains(&status.as_str()),
            "case {case:?}: the first read must report a terminal status, got {status:?} in \
             {read}"
        );
        assert_eq!(
            status, "COMPLETED",
            "case {case:?}: the benchmark of a deployed model completes, got {read}"
        );
        assert!(
            read.get("FailureReason").is_none(),
            "case {case:?}: a COMPLETED job states no failure, got {read}"
        );

        // Every endpoint the job named is reported as an existing endpoint's performance,
        // with the metrics the invocations against it measured.
        let performed = performed_endpoints(&read);
        for endpoint in endpoints {
            assert!(
                performed.iter().any(|named| named == endpoint),
                "case {case:?}: EndpointPerformances must report {endpoint:?}, got {performed:?} \
                 in {read}"
            );
        }
        assert_eq!(
            performed.len(),
            endpoints.len(),
            "case {case:?}: one performance per endpoint under test, got {performed:?}"
        );
        let performances: Vec<Value> = read
            .get("EndpointPerformances")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for entry in &performances {
            for member in ["MaxInvocations", "ModelLatency"] {
                let measured = entry
                    .pointer(&format!("/Metrics/{member}"))
                    .and_then(Value::as_i64);
                assert!(
                    measured.is_some_and(|measured| measured >= 1),
                    "case {case:?}: a reported performance carries the {member} its \
                     invocations measured, got {measured:?} in {entry}"
                );
            }
        }

        // RULE TWO: each benchmarked endpoint has a scaling recommendation, pickable by the
        // endpoint's name or by the recommendation's own id, and the request's utilisation and
        // anticipated traffic do not disorder the bounds.
        let carried = recommended(&read);
        for endpoint in endpoints {
            let id = carried
                .iter()
                .find(|(named, _)| named == endpoint)
                .map(|(_, id)| id.clone())
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: InferenceRecommendations must carry {endpoint:?}, got \
                         {carried:?} in {read}"
                    )
                });
            // Rows of the inner table: how the recommendation is picked, and what the request
            // asks the configuration to plan for — the ends of the modelled
            // `UtilizationPercentagePerCore` range (1..100) as well as a value inside it, and
            // an anticipated traffic band beside no band at all.
            let picks = [
                json!({ "EndpointName": endpoint }),
                json!({ "RecommendationId": id }),
            ];
            let plans = [
                json!({}),
                json!({ "TargetCpuUtilizationPerCore": 1 }),
                json!({ "TargetCpuUtilizationPerCore": 100 }),
                json!({
                    "TargetCpuUtilizationPerCore": 50,
                    "ScalingPolicyObjective": {
                        "MinInvocationsPerMinute": 1,
                        "MaxInvocationsPerMinute": 1_000_000,
                    },
                }),
            ];
            for pick in &picks {
                for plan in &plans {
                    let case = format!("{case}: {endpoint} picked by {pick} planning {plan}");
                    let (status, answered) = scaling(&router, job_name, pick, plan).await;
                    assert_eq!(
                        status, 200,
                        "case {case:?}: the scaling recommendation must be served, got {status} \
                         with {answered}"
                    );
                    assert_scaling(&case, &answered, job_name, endpoint);
                }
            }
        }
    }
}

/// RULE ONE and RULE TWO for a job that names NO existing endpoint: SageMaker benchmarks an
/// endpoint of its own for the model the input configuration names, so the job completes with a
/// recommendation on that endpoint, reports no existing endpoint's performance, and a scaling
/// request naming an endpoint the job did not benchmark is refused as not found.
#[tokio::test]
async fn a_job_that_names_no_endpoint_benchmarks_one_of_its_own() {
    let case = "no endpoint under test";
    let router = emulator();
    given_bucket(&router).await;
    given_role(&router).await;
    let artifact = trained_artifact(&router, case, "own-run", FEATURES).await;
    deploy(
        &router,
        case,
        "ranker-own",
        "endpoint-own",
        "primary",
        Some(&artifact),
    )
    .await;

    let read = benchmarked(&router, case, "job-own", Some("ranker-own"), &[]).await;
    assert_eq!(
        status_of(&read),
        "COMPLETED",
        "case {case:?}: the benchmark of a deployed model completes, got {read}"
    );
    let carried = recommended(&read);
    assert_eq!(
        carried.len(),
        1,
        "case {case:?}: one test was planned, so one recommendation is reported, got \
         {carried:?} in {read}"
    );
    let (benchmarked_endpoint, _) = carried[0].clone();
    assert_ne!(
        benchmarked_endpoint, "endpoint-own",
        "case {case:?}: the job named no existing endpoint, so the one it tested is its own, \
         got {read}"
    );
    assert!(
        read.get("EndpointPerformances").is_none(),
        "case {case:?}: no EXISTING endpoint was under test, so none has a performance, got \
         {read}"
    );

    // The endpoint the job did benchmark has a recommendation to scale.
    let (status, answered) = scaling(
        &router,
        "job-own",
        &json!({ "EndpointName": benchmarked_endpoint }),
        &json!({}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the benchmarked endpoint must be served, got {status} with {answered}"
    );
    assert_scaling(case, &answered, "job-own", &benchmarked_endpoint);

    // An endpoint no recommendation of the job carries is the modelled refusal.
    let (status, refused) = scaling(
        &router,
        "job-own",
        &json!({ "EndpointName": "endpoint-own" }),
        &json!({}),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: an endpoint the job did not benchmark is refused, got {status} with \
         {refused}"
    );
    let code = refused
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        code.contains("ResourceNotFound"),
        "case {case:?}: expected the modelled ResourceNotFound, got {code:?} in {refused}"
    );
}
