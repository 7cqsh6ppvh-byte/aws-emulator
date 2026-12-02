// SPDX-License-Identifier: CC0-1.0

//! The documented train → deploy → infer chain REACHES A VERDICT, and the endpoint records the
//! exchange it served where its deployment asks for it.
//!
//! The rules under test:
//!
//! * RULE ONE — every resource the chain creates walks to a TERMINAL status and stops there, so
//!   a client polling it terminates: `DescribeTrainingJob` reports `TrainingJobStatus` and
//!   `SecondaryStatus` (both required enums) in the order the model lists their stages, ending
//!   at `Completed`, with `ModelArtifacts$S3ModelArtifacts` (required) naming an object Amazon
//!   S3 itself holds once the job has settled; `DescribeEndpoint` reports `EndpointStatus`
//!   walking `Creating` → `InService` beside the `EndpointConfigName` the endpoint was created
//!   from, its `ProductionVariants` and the capture configuration in force. No status read ever
//!   goes backwards, and the whole chain — train, register the model, configure, host, invoke —
//!   is traversable inside ONE poll loop per resource.
//! * RULE TWO — a model fitted on a labelled tabular channel for the learning task its
//!   `HyperParameters` declare answers inside the range that task's output is defined on (a
//!   logistic task: the closed unit interval) and SEPARATES the regions its labels occupy: a
//!   record drawn from the region the positive label was carried on is scored above one drawn
//!   from the region the negative label was carried on, because the parameters behind the
//!   variant are the ones the run fitted on that channel and wrote to the `ModelDataUrl` the
//!   variant's model names.
//! * RULE THREE — an endpoint whose deployment carries a `DataCaptureConfig` at the whole
//!   sampling share writes one newline-delimited JSON record per served invocation beneath
//!   `DestinationS3Uri`, on a key carrying the endpoint's own name, each record PAIRING
//!   `captureData.endpointInput` (the payload as it was submitted) with
//!   `captureData.endpointOutput` (the inference as it was answered) for the configured
//!   `CaptureOptions` — so the request and the answer leg of one invocation can be joined by
//!   reading the destination back.
//!
//! Only a cross-service suite can ask this: the flow spans four services over ONE engine
//! exactly as `core/router/src/lib.rs` mounts them — IAM for the role the run and the capture
//! write are made as, Amazon S3 for the training data, the artifact and the capture objects, the
//! SageMaker control plane to train and deploy, and the SageMaker runtime to invoke. The harness
//! (the emulator, the request builders, the role, the reading of an answer's predictions) is the
//! serving suite's ([`crate::sagemaker_endpoint_serves_a_trained_model`]) rather than a second
//! copy of it, and the listing and reading of the destination's objects is the capture suite's
//! ([`crate::sagemaker_endpoint_captures_invocations_to_s3`]).
//!
//! The rows differ along what the rules generalise over: how many feature columns the channel
//! carries, how many records each label is carried on, how far apart the regions the two labels
//! occupy lie, how many passes the request asks the fit for, which halves of the exchange
//! `CaptureOptions` asks for, whether `CaptureContentTypeHeader` names the payload's media type,
//! and the form the capture destination's prefix takes.

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::sagemaker_endpoint_captures_invocations_to_s3::{keys_under, object_text};
use crate::sagemaker_endpoint_serves_a_trained_model::{
    control_ok, emulator, given_bucket, given_object, given_role, image, invoke, predictions, send,
    BUCKET, SETTLE_BUDGET, SETTLE_POLL,
};

/// The variant every endpoint below hosts its one model on.
const VARIANT: &str = "AllTraffic";

/// The media type the records below are carried and answered in.
const CSV: &str = "text/csv";

/// `TrainingJobStatus`'s members in the order a job that completes passes through them
/// (`smithy_query(query="shape",shape="TrainingJobStatus")`: the enum's terminal members are
/// `Completed`, `Failed` and `Stopped`).
const TRAINING_JOB_STATUS_ORDER: [&str; 2] = ["InProgress", "Completed"];

/// The statuses that end a training job's walk, whichever of them it reaches.
const TRAINING_JOB_TERMINAL: [&str; 3] = ["Completed", "Failed", "Stopped"];

/// `SecondaryStatus`'s members in the order `DescribeTrainingJob$SecondaryStatus` documents them
/// for a job that completes — the job starts, its instances come up, the data comes down, the
/// fit runs, the artifacts go up (`smithy_query(query="shape",shape="SecondaryStatus")`). A run
/// enters only the stages its own work has, so an observed walk is a SUBSEQUENCE of this.
const SECONDARY_STATUS_ORDER: [&str; 8] = [
    "Starting",
    "LaunchingMLInstances",
    "PreparingTrainingStack",
    "Downloading",
    "DownloadingTrainingImage",
    "Training",
    "Uploading",
    "Completed",
];

/// `EndpointStatus`'s members in the order an endpoint that comes up passes through them
/// (`smithy_query(query="shape",shape="EndpointStatus")`).
const ENDPOINT_STATUS_ORDER: [&str; 2] = ["Creating", "InService"];

/// The statuses that end an endpoint's creation, whichever of them it reaches.
const ENDPOINT_TERMINAL: [&str; 2] = ["InService", "Failed"];

/// `CaptureOption$CaptureMode`'s members
/// (`smithy_query(query="shape",shape="CaptureMode")`).
const CAPTURE_MODE_INPUT: &str = "Input";
const CAPTURE_MODE_OUTPUT: &str = "Output";
const CAPTURE_MODE_INPUT_AND_OUTPUT: &str = "InputAndOutput";

/// One row of the table: the channel the model is fitted on, the separation its labels have to
/// be answered with, and what its deployment captures.
struct Row {
    case: &'static str,
    /// How many feature columns each record carries.
    features: usize,
    /// How many records each of the two labels is carried on.
    rows_per_label: usize,
    /// The window the NEGATIVE label's features are drawn from.
    low_region: (f64, f64),
    /// The window the POSITIVE label's features are drawn from.
    high_region: (f64, f64),
    /// How many passes the request asks the fit for (`num_round`).
    rounds: &'static str,
    /// How much the positive region's score has to exceed the negative region's.
    separation: f64,
    /// The prefix the capture destination names, under the bucket.
    prefix: &'static str,
    /// The `CaptureOptions` the deployment carries.
    modes: &'static [&'static str],
    /// Whether `CaptureContentTypeHeader` names the payload's media type.
    names_content_type: bool,
}

/// The table.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one feature column, regions far apart, both halves captured",
            features: 1,
            rows_per_label: 12,
            low_region: (0.0, 1.0),
            high_region: (3.0, 4.0),
            rounds: "10",
            separation: 0.2,
            prefix: "capture/",
            modes: &[CAPTURE_MODE_INPUT, CAPTURE_MODE_OUTPUT],
            names_content_type: true,
        },
        Row {
            case: "three feature columns, regions far apart, the whole exchange captured",
            features: 3,
            rows_per_label: 10,
            low_region: (0.0, 1.0),
            high_region: (5.0, 6.0),
            rounds: "30",
            separation: 0.2,
            prefix: "nested/capture-io",
            modes: &[CAPTURE_MODE_INPUT_AND_OUTPUT],
            names_content_type: false,
        },
        Row {
            case: "two feature columns, adjacent regions, the answer alone captured",
            features: 2,
            rows_per_label: 16,
            low_region: (0.0, 1.0),
            high_region: (1.2, 2.2),
            rounds: "10",
            // Adjacent regions are harder to tell apart than distant ones, so the rule asked of
            // this row is the ORDER of the two scores with room to spare, not the same margin.
            separation: 0.01,
            prefix: "capture-adjacent",
            modes: &[CAPTURE_MODE_OUTPUT],
            names_content_type: true,
        },
    ]
}

impl Row {
    /// The feature columns of a record at `step` of the way through `region`, each column offset
    /// from the one before it so the columns are not one repeated value.
    fn record_at(&self, region: (f64, f64), step: f64) -> Vec<f64> {
        let (low, high) = region;
        let span = high - low;
        let value = low + span * step;
        (0..self.features)
            .map(|column| value + span * 0.1 * column as f64)
            .collect()
    }

    /// The labelled channel the job is trained on: `rows_per_label` records of each label, the
    /// label in the first column ("the target variable in the first column and the input data in
    /// the remaining columns", which is what a built-in algorithm's `text/csv` channel carries)
    /// and the features drawn from that label's own region.
    fn channel(&self) -> String {
        let mut csv = String::new();
        for index in 0..self.rows_per_label {
            let step = if self.rows_per_label <= 1 {
                0.0
            } else {
                index as f64 / (self.rows_per_label - 1) as f64
            };
            for (label, region) in [(0.0, self.low_region), (1.0, self.high_region)] {
                let mut fields = vec![format!("{label}")];
                fields.extend(
                    self.record_at(region, step)
                        .iter()
                        .map(|value| format!("{value}")),
                );
                csv.push_str(&fields.join(","));
                csv.push('\n');
            }
        }
        csv
    }

    /// One `text/csv` invocation payload: the record at the middle of `region`.
    fn payload(&self, region: (f64, f64)) -> String {
        self.record_at(region, 0.5)
            .iter()
            .map(|value| format!("{value}"))
            .collect::<Vec<String>>()
            .join(",")
    }

    /// The `DataCaptureConfig` the deployment carries: the whole sampling share, so every served
    /// invocation is captured.
    fn capture_config(&self) -> Value {
        let mut config = json!({
            "EnableCapture": true,
            "InitialSamplingPercentage": 100,
            "DestinationS3Uri": format!("s3://{BUCKET}/{}", self.prefix),
            "CaptureOptions": self
                .modes
                .iter()
                .map(|mode| json!({ "CaptureMode": mode }))
                .collect::<Vec<Value>>(),
        });
        if self.names_content_type {
            config["CaptureContentTypeHeader"] = json!({ "CsvContentTypes": [CSV] });
        }
        config
    }

    /// Whether `CaptureOptions` asks for the request half.
    fn captures_input(&self) -> bool {
        self.modes
            .iter()
            .any(|mode| *mode == CAPTURE_MODE_INPUT || *mode == CAPTURE_MODE_INPUT_AND_OUTPUT)
    }

    /// Whether `CaptureOptions` asks for the answer half.
    fn captures_output(&self) -> bool {
        self.modes
            .iter()
            .any(|mode| *mode == CAPTURE_MODE_OUTPUT || *mode == CAPTURE_MODE_INPUT_AND_OUTPUT)
    }
}

/// Poll `reader` until `member` reaches one of `terminal`, answering the read at each value
/// `member` TOOK, in the order it took them.
///
/// The wait is for the CONDITION, re-read in a loop until a generous deadline passes, so a loaded
/// host does not fail a case the clock would have served.
async fn walked(
    router: &MultiServiceRouter,
    case: &str,
    reader: &str,
    body: &Value,
    member: &str,
    terminal: &[&str],
) -> Vec<Value> {
    let deadline = Instant::now() + SETTLE_BUDGET;
    let mut observed: Vec<Value> = Vec::new();
    loop {
        let read = control_ok(router, reader, body).await;
        let status = read
            .get(member)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let changed = observed
            .last()
            .and_then(|last| last.get(member).and_then(Value::as_str))
            .is_none_or(|last| last != status);
        if changed {
            observed.push(read.clone());
        }
        if terminal.contains(&status.as_str()) {
            return observed;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {reader} never reported a terminal {member}; last read {read}"
        );
        tokio::time::sleep(SETTLE_POLL).await;
    }
}

/// The value `member` took at each read of `observed`.
fn statuses(observed: &[Value], member: &str) -> Vec<String> {
    observed
        .iter()
        .map(|read| {
            read.get(member)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// Whether `observed` is a subsequence of `order`: every status is one the model declares, and
/// none of them came before a status that is earlier in the walk.
fn in_modelled_order(observed: &[String], order: &[&str]) -> bool {
    let mut reached = 0_usize;
    for status in observed {
        match order
            .iter()
            .skip(reached)
            .position(|declared| declared == status)
        {
            Some(found) => reached += found + 1,
            None => return false,
        }
    }
    true
}

/// Poll the destination's listing until it holds `wanted` keys, answering them.
async fn captured_keys(
    router: &MultiServiceRouter,
    case: &str,
    prefix: &str,
    wanted: usize,
) -> Vec<String> {
    let deadline = Instant::now() + SETTLE_BUDGET;
    loop {
        let keys = keys_under(router, prefix).await;
        if keys.len() >= wanted {
            return keys;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the capture destination {prefix:?} never held {wanted} objects; it \
             holds {keys:?}"
        );
        tokio::time::sleep(SETTLE_POLL).await;
    }
}

/// The halves one capture record pairs: the data of its request half and of its answer half, each
/// when the record carries it.
fn paired(record: &Value) -> (Option<String>, Option<String>) {
    let half = |name: &str| {
        record
            .pointer(&format!("/captureData/{name}/data"))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    (half("endpointInput"), half("endpointOutput"))
}

/// Train a job named `name` on `row`'s channel, answering the reads its status walk went through.
async fn train(router: &MultiServiceRouter, row: &Row, name: &str, role_arn: &str) -> Vec<Value> {
    let key = format!("{name}/train/train.csv");
    given_object(router, &key, &row.channel()).await;
    control_ok(
        router,
        "CreateTrainingJob",
        &json!({
            "TrainingJobName": name,
            "AlgorithmSpecification": {
                // The repository SageMaker publishes its gradient-boosting algorithm under, so
                // the `objective` hyperparameter below is the one that algorithm documents.
                "TrainingImage": image(),
                "TrainingInputMode": "File",
            },
            "HyperParameters": { "objective": "binary:logistic", "num_round": row.rounds },
            "RoleArn": role_arn,
            "InputDataConfig": [{
                "ChannelName": "train",
                "DataSource": {
                    "S3DataSource": {
                        "S3DataType": "S3Prefix",
                        "S3Uri": format!("s3://{BUCKET}/{name}/train/"),
                    },
                },
                "ContentType": CSV,
            }],
            "OutputDataConfig": { "S3OutputPath": format!("s3://{BUCKET}/{name}/output/") },
            "ResourceConfig": {
                "InstanceType": "ml.m5.large",
                "InstanceCount": 1,
                "VolumeSizeInGB": 10,
            },
            "StoppingCondition": { "MaxRuntimeInSeconds": 3600 },
        }),
    )
    .await;
    walked(
        router,
        row.case,
        "DescribeTrainingJob",
        &json!({ "TrainingJobName": name }),
        "TrainingJobStatus",
        &TRAINING_JOB_TERMINAL,
    )
    .await
}

/// RULES ONE, TWO and THREE: the documented chain settles, serves the regions its labels occupy
/// apart, and captures each exchange under the destination its deployment named.
#[tokio::test]
async fn the_documented_chain_settles_serves_and_captures_what_it_served() {
    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        // One emulator per row, so no row reads another's bucket, role, job or endpoint.
        let router = emulator();
        // The bucket the channel, the artifact and the capture objects live in.
        given_bucket(&router).await;
        let role_arn = given_role(&router).await;
        let name = format!("chain-{index}");
        let endpoint = format!("{name}-endpoint");
        let config = format!("{name}-config");

        // RULE ONE, the training job: the walk reaches a terminal status, in the order the model
        // declares its stages, and names the artifact it wrote.
        let walk = train(&router, row, &name, &role_arn).await;
        let job_statuses = statuses(&walk, "TrainingJobStatus");
        assert!(
            in_modelled_order(&job_statuses, &TRAINING_JOB_STATUS_ORDER),
            "case {case:?}: TrainingJobStatus must walk the modelled order \
             {TRAINING_JOB_STATUS_ORDER:?}, got {job_statuses:?}"
        );
        assert_eq!(
            job_statuses.last().map(String::as_str),
            Some("Completed"),
            "case {case:?}: the run must settle Completed, got {job_statuses:?}"
        );
        let secondary = statuses(&walk, "SecondaryStatus");
        assert!(
            secondary.iter().all(|status| !status.is_empty()),
            "case {case:?}: SecondaryStatus is required at every read, got {secondary:?}"
        );
        assert!(
            in_modelled_order(&secondary, &SECONDARY_STATUS_ORDER),
            "case {case:?}: SecondaryStatus must walk the modelled order \
             {SECONDARY_STATUS_ORDER:?}, got {secondary:?}"
        );
        let completed = walk
            .last()
            .unwrap_or_else(|| panic!("case {case:?}: the job reported no read at all"));
        assert_eq!(
            completed.get("SecondaryStatus").and_then(Value::as_str),
            Some("Completed"),
            "case {case:?}: a completed job's secondary status, got {completed}"
        );
        assert_eq!(
            completed.get("FailureReason"),
            None,
            "case {case:?}: a completed job names no failure, got {completed}"
        );
        let artifact = completed
            .pointer("/ModelArtifacts/S3ModelArtifacts")
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!("case {case:?}: the completed job names no artifact: {completed}")
            })
            .to_string();
        let prefix = format!("s3://{BUCKET}/{name}/output/");
        assert!(
            artifact.starts_with(&prefix),
            "case {case:?}: the artifact must be written under the job's output location \
             {prefix:?}, got {artifact:?}"
        );
        // BACKED: the object the describe names is one Amazon S3 itself holds.
        let artifact_key = artifact
            .strip_prefix(&format!("s3://{BUCKET}/"))
            .unwrap_or_default()
            .to_string();
        let held = send(
            &router,
            "s3",
            "GET",
            &format!("/{BUCKET}/{artifact_key}"),
            &[],
            Vec::new(),
        )
        .await;
        assert_eq!(
            held.status,
            200,
            "case {case:?}: Amazon S3 must hold the artifact at {artifact_key:?}, got {} {}",
            held.status,
            held.text()
        );

        // The model, the configuration carrying the capture destination, and the endpoint.
        control_ok(
            &router,
            "CreateModel",
            &json!({
                "ModelName": name,
                "PrimaryContainer": { "Image": image(), "ModelDataUrl": artifact },
                "ExecutionRoleArn": role_arn,
            }),
        )
        .await;
        control_ok(
            &router,
            "CreateEndpointConfig",
            &json!({
                "EndpointConfigName": config,
                "ProductionVariants": [{
                    "VariantName": VARIANT,
                    "ModelName": name,
                    "InstanceType": "ml.m5.large",
                    "InitialInstanceCount": 1,
                }],
                "DataCaptureConfig": row.capture_config(),
            }),
        )
        .await;
        control_ok(
            &router,
            "CreateEndpoint",
            &json!({ "EndpointName": endpoint, "EndpointConfigName": config }),
        )
        .await;

        // RULE ONE, the endpoint: the walk reaches InService and reports what is deployed.
        let hosting = walked(
            &router,
            case,
            "DescribeEndpoint",
            &json!({ "EndpointName": endpoint }),
            "EndpointStatus",
            &ENDPOINT_TERMINAL,
        )
        .await;
        let endpoint_statuses = statuses(&hosting, "EndpointStatus");
        assert!(
            in_modelled_order(&endpoint_statuses, &ENDPOINT_STATUS_ORDER),
            "case {case:?}: EndpointStatus must walk the modelled order \
             {ENDPOINT_STATUS_ORDER:?}, got {endpoint_statuses:?}"
        );
        assert_eq!(
            endpoint_statuses.last().map(String::as_str),
            Some("InService"),
            "case {case:?}: the endpoint must settle InService, got {endpoint_statuses:?}"
        );
        let serving = hosting
            .last()
            .unwrap_or_else(|| panic!("case {case:?}: the endpoint reported no read at all"));
        assert_eq!(
            serving.get("EndpointConfigName").and_then(Value::as_str),
            Some(config.as_str()),
            "case {case:?}: the endpoint must report the configuration it was created from, got \
             {serving}"
        );
        assert_eq!(
            serving
                .pointer("/ProductionVariants/0/VariantName")
                .and_then(Value::as_str),
            Some(VARIANT),
            "case {case:?}: the endpoint must report the variant it hosts, got {serving}"
        );
        assert_eq!(
            serving
                .pointer("/DataCaptureConfig/DestinationS3Uri")
                .and_then(Value::as_str),
            Some(format!("s3://{BUCKET}/{}", row.prefix).as_str()),
            "case {case:?}: the endpoint must report the capture destination in force, got \
             {serving}"
        );

        // RULE TWO: each region is answered inside the task's own range, the positive region
        // above the negative one.
        let mut scores: Vec<f64> = Vec::new();
        let mut answered: Vec<(String, String)> = Vec::new();
        for (which, region) in [("negative", row.low_region), ("positive", row.high_region)] {
            let payload = row.payload(region);
            let answer = invoke(
                &router,
                &endpoint,
                &[("content-type", CSV), ("accept", CSV)],
                payload.as_bytes(),
            )
            .await;
            assert_eq!(
                answer.status,
                200,
                "case {case:?}: the {which} region's record must be served, got {} with {}",
                answer.status,
                answer.text()
            );
            let served = predictions(&answer, case);
            assert_eq!(
                served.len(),
                1,
                "case {case:?}: one prediction for the {which} region's record, got {served:?}"
            );
            let score = served[0];
            assert!(
                score.is_finite() && (0.0..=1.0).contains(&score),
                "case {case:?}: a logistic task answers a probability, so the {which} region's \
                 score must lie in [0, 1], got {score}"
            );
            scores.push(score);
            answered.push((payload, answer.text()));
        }
        assert!(
            scores[1] - scores[0] > row.separation,
            "case {case:?}: the positive region's score must exceed the negative region's by \
             more than {}, got {scores:?}",
            row.separation
        );

        // RULE THREE: one capture record per served invocation, under the destination, pairing
        // the halves CaptureOptions asked for.
        let keys = captured_keys(&router, case, row.prefix, answered.len()).await;
        assert_eq!(
            keys.len(),
            answered.len(),
            "case {case:?}: one served invocation is one capture object, got {keys:?}"
        );
        let under = format!("{}/{endpoint}/", row.prefix.trim_end_matches('/'));
        let mut pairs: Vec<(Option<String>, Option<String>)> = Vec::new();
        for key in &keys {
            assert!(
                key.starts_with(&under) && key.ends_with(".jsonl"),
                "case {case:?}: a capture object's key carries the endpoint's name under the \
                 destination {under:?}, got {key:?}"
            );
            let text = object_text(&router, key).await;
            for line in text.lines() {
                let record: Value = serde_json::from_str(line).unwrap_or_else(|error| {
                    panic!("case {case:?}: {line:?} is no JSON record: {error}")
                });
                let (input, output) = paired(&record);
                assert_eq!(
                    input.is_some(),
                    row.captures_input(),
                    "case {case:?}: CaptureOptions decides whether the request half is \
                     recorded, got {record}"
                );
                assert_eq!(
                    output.is_some(),
                    row.captures_output(),
                    "case {case:?}: CaptureOptions decides whether the answer half is recorded, \
                     got {record}"
                );
                pairs.push((input, output));
            }
        }
        for (payload, body) in &answered {
            let expected_input = row.captures_input().then(|| payload.clone());
            let expected_output = row.captures_output().then(|| body.clone());
            assert!(
                pairs.contains(&(expected_input.clone(), expected_output.clone())),
                "case {case:?}: the destination must pair the payload {expected_input:?} with \
                 the inference {expected_output:?} it was answered, got {pairs:?}"
            );
        }
        // The captured answer half is the score the invocation was served, in the task's range.
        for (_, output) in &pairs {
            if let Some(output) = output {
                let captured: f64 = output.trim().parse().unwrap_or_else(|error| {
                    panic!("case {case:?}: the captured answer {output:?} is no number: {error}")
                });
                assert!(
                    (0.0..=1.0).contains(&captured) && scores.iter().any(|score| {
                        (score - captured).abs() < 1e-9
                    }),
                    "case {case:?}: the captured answer must be one of the scores served \
                     {scores:?}, got {captured}"
                );
            }
        }
    }
}
