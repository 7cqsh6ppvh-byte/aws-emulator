// SPDX-License-Identifier: CC0-1.0

//! What SageMaker TELLS a caller whose request names something this account does not hold:
//! the error CODE it answers with, the envelope member the sentence travels in, and the
//! sentence itself.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, so what
//! is asserted is what a client branching on an error sees.
//!
//! The rules under test, one per test, each asserted over a TABLE rather than one call:
//!
//! 1. an `AutoMLJobName` that resolves to no AutoML job is HTTP 400 `ResourceNotFound`
//!    whose `Message` is `Amazon SageMaker can't find an AutoML job called <name>.`;
//! 2. a `TrainingSessionName` that resolves to no session is HTTP 400 `ResourceNotFound`
//!    whose `Message` is `Training session not found: <name>` — for every operation of
//!    that family, which is the whole set of calls that take the member;
//! 3. a job name a `Describe*Job` reader cannot resolve is HTTP 400 `ValidationException`
//!    whose `message` is `Could not find requested job with name: <name>` — for the batch
//!    transform and the processing job alike;
//! 4. a `CallbackToken` no pipeline-execution step is waiting for is HTTP 400
//!    `AccessDeniedException` whose `Message` is the fixed sentence naming the operation
//!    the worker called, carrying nothing of the token presented.
//!
//! Rows differ along what each rule generalises over: the name's length (on each published
//! bound of the member and in between), how it misses (never created, a prefix of a stored
//! name, a suffix added to one, a case shift of one), the Region the caller signed for, the
//! operation of the family, and — for the token — its character class and whether the
//! worker sent a reason with it.

use serde_json::{json, Value};

use crate::inference_deployment_lifecycle::{error_code, Emulator, ACCOUNT};
use crate::processing_job_not_found_refusals::minimal_create;
use crate::training_session_lifecycle::create_request;

/// The Regions the tables sign for: the one the stored resources are created in, and a
/// second, so a refusal is shown not to depend on the Region the caller signed for.
const REGIONS: [&str; 2] = ["us-east-1", "eu-west-2"];

/// A member of an error body read with NO casing tolerance: which spelling the envelope
/// uses is itself part of what a client reads, so each test names the one it requires.
fn exact_member(body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("expected a string member {member} in {body}"))
        .to_string()
}

/// One name that resolves to nothing: the case naming how it misses, and the name.
struct Miss {
    case: &'static str,
    name: String,
}

/// RULE 1: `DescribeAutoMLJobV2` refuses an `AutoMLJobName` the account holds no job under
/// with HTTP 400 `ResourceNotFound`, whose `Message` is SageMaker's sentence for this
/// resource over the name the request carried.
#[tokio::test]
async fn an_unresolvable_auto_ml_job_name_is_refused_with_this_services_sentence() {
    let emulator = Emulator::new();
    emulator
        .ok(
            "CreateAutoMLJobV2",
            &json!({
                "AutoMLJobName": "storedautomljob",
                "AutoMLJobInputDataConfig": [{
                    "ChannelType": "training",
                    "ContentType": "text/csv;header=present",
                    "CompressionType": "None",
                    "DataSource": {
                        "S3DataSource": {
                            "S3DataType": "S3Prefix",
                            "S3Uri": "s3://autopilot-input/train/",
                        },
                    },
                }],
                "OutputDataConfig": { "S3OutputPath": "s3://autopilot-output/jobs/" },
                "AutoMLProblemTypeConfig": { "TabularJobConfig": { "TargetAttributeName": "y" } },
                "RoleArn": format!("arn:aws:iam::{ACCOUNT}:role/AutoMLRole"),
            }),
        )
        .await;

    // `AutoMLJobName` is `len 1..32, pattern ^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,31}$`
    // (smithy_query operation=DescribeAutoMLJobV2), so the rows sit on both published
    // bounds and in between.
    let misses = [
        Miss {
            case: "never created",
            name: "absentautomljob".to_string(),
        },
        Miss {
            case: "the shortest name the model allows",
            name: "z".to_string(),
        },
        Miss {
            case: "the longest name the model allows",
            name: format!("a{}b", "0".repeat(30)),
        },
        Miss {
            case: "a prefix of the stored name",
            name: "storedautoml".to_string(),
        },
        Miss {
            case: "a suffix added to the stored name",
            name: "storedautomljob2".to_string(),
        },
        Miss {
            case: "a hyphenated name nothing holds",
            name: "absent-automl-job".to_string(),
        },
    ];

    for region in REGIONS {
        for Miss { case, name } in &misses {
            let case = format!("{case} / {region}");
            let (status, refused) = emulator
                .call_in(
                    region,
                    "DescribeAutoMLJobV2",
                    &json!({ "AutoMLJobName": name }),
                )
                .await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                (400, "ResourceNotFound"),
                "case {case:?}: expected 400 ResourceNotFound, got {status} with {refused}"
            );
            assert_eq!(
                exact_member(&refused, "Message"),
                format!("Amazon SageMaker can't find an AutoML job called {name}."),
                "case {case:?}: the refusal must carry this service's sentence over the name \
                 the request sent, got {refused}"
            );
        }
    }
}

/// RULE 2: every operation that takes a `TrainingSessionName` refuses a name the account
/// holds no session under with HTTP 400 `ResourceNotFound`, whose `Message` is the
/// training-session sentence over the name the request carried.
#[tokio::test]
async fn an_unresolvable_training_session_name_is_refused_the_same_way_by_every_call() {
    let emulator = Emulator::new();
    emulator
        .ok("CreateTrainingSession", &create_request("present", json!({})))
        .await;

    // Every operation of the family: the reader, the stop and the delete all address a
    // session by this one member and by nothing else.
    let operations = [
        "DescribeTrainingSession",
        "StopTrainingSession",
        "DeleteTrainingSession",
    ];

    // `TrainingSessionName` is `len 1..63, pattern ^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$`
    // (smithy_query operation=StopTrainingSession): both published bounds and in between.
    let misses = [
        Miss {
            case: "never created",
            name: "absent".to_string(),
        },
        Miss {
            case: "the shortest name the model allows",
            name: "z".to_string(),
        },
        Miss {
            case: "the longest name the model allows",
            name: format!("a{}b", "y".repeat(61)),
        },
        Miss {
            case: "a prefix of the stored name",
            name: "presen".to_string(),
        },
        Miss {
            case: "a suffix added to the stored name",
            name: "present2".to_string(),
        },
        Miss {
            case: "a case shift of the stored name",
            name: "Present".to_string(),
        },
    ];

    for operation in operations {
        for region in REGIONS {
            for Miss { case, name } in &misses {
                let case = format!("{operation} / {case} / {region}");
                let (status, refused) = emulator
                    .call_in(region, operation, &json!({ "TrainingSessionName": name }))
                    .await;
                assert_eq!(
                    (status, error_code(&refused).as_str()),
                    (400, "ResourceNotFound"),
                    "case {case:?}: expected 400 ResourceNotFound, got {status} with {refused}"
                );
                assert_eq!(
                    exact_member(&refused, "Message"),
                    format!("Training session not found: {name}"),
                    "case {case:?}: the refusal must name the session the request asked for, \
                     got {refused}"
                );
            }
        }
    }

    // The stored session is untouched by every refusal above: it still reads back.
    let (status, present) = emulator
        .call(
            "DescribeTrainingSession",
            &json!({ "TrainingSessionName": "present" }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"the stored session\": a refused call must change nothing, got {status} with \
         {present}"
    );
}

/// RULE 3: a `Describe*Job` reader whose job name resolves to nothing is refused with HTTP
/// 400 `ValidationException` and the job readers' sentence over the name the request
/// carried — the same answer for the batch transform job and for the processing job.
#[tokio::test]
async fn an_unresolvable_job_name_is_refused_as_a_validation_exception_naming_the_job() {
    let emulator = Emulator::new();
    emulator
        .ok(
            "CreateModel",
            &json!({ "ModelName": "transformmodel", "PrimaryContainer": { "Image": "demo:1" } }),
        )
        .await;
    emulator
        .ok(
            "CreateTransformJob",
            &json!({
                "TransformJobName": "stored-transform-job",
                "ModelName": "transformmodel",
                "TransformInput": {
                    "DataSource": {
                        "S3DataSource": {
                            "S3DataType": "S3Prefix",
                            "S3Uri": "s3://demo-bucket/input/",
                        },
                    },
                },
                "TransformOutput": { "S3OutputPath": "s3://demo-bucket/output/" },
                "TransformResources": { "InstanceType": "ml.m5.large", "InstanceCount": 1 },
            }),
        )
        .await;
    emulator
        .ok("CreateProcessingJob", &minimal_create("stored-proc-job"))
        .await;

    // The readers of this class, with the member each addresses its job by. Both members
    // are `len 1..63, pattern ^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$` (smithy_query
    // operation=DescribeTransformJob / DescribeProcessingJob), so one miss table serves
    // both.
    let readers = [
        ("DescribeTransformJob", "TransformJobName", "stored-transform-job"),
        ("DescribeProcessingJob", "ProcessingJobName", "stored-proc-job"),
    ];
    let misses = [
        ("never created", "absent-job".to_string()),
        ("the shortest name the model allows", "z".to_string()),
        (
            "the longest name the model allows",
            format!("a{}b", "0".repeat(61)),
        ),
        ("a hyphenated name nothing holds", "no-such-job-here".to_string()),
    ];

    for (operation, member, stored) in readers {
        // Rows that MISS by being near the stored name are built from that reader's own
        // stored job, so each reader is asked about a name its store nearly holds.
        let near: Vec<(&str, String)> = vec![
            ("a prefix of the stored name", stored[..stored.len() - 2].to_string()),
            ("a suffix added to the stored name", format!("{stored}2")),
            ("a case shift of the stored name", stored.to_uppercase()),
        ];
        for region in REGIONS {
            for (case, name) in misses.iter().chain(near.iter()) {
                let case = format!("{operation} / {case} / {region}");
                let (status, refused) = emulator
                    .call_in(region, operation, &json!({ member: name }))
                    .await;
                assert_eq!(
                    (status, error_code(&refused).as_str()),
                    (400, "ValidationException"),
                    "case {case:?}: expected 400 ValidationException, got {status} with {refused}"
                );
                assert_eq!(
                    exact_member(&refused, "message"),
                    format!("Could not find requested job with name: {name}"),
                    "case {case:?}: the refusal must name the job the request asked for, got \
                     {refused}"
                );
            }
            // The stored job still reads back: a refused read changes nothing.
            let (status, served) = emulator
                .call_in(region, operation, &json!({ member: stored }))
                .await;
            assert_eq!(
                status, 200,
                "case {operation} / \"the stored job\" / {region}: got {status} with {served}"
            );
        }
    }
}

/// RULE 4: a `CallbackToken` no pipeline-execution step is waiting for is refused as an
/// AUTHORIZATION failure — HTTP 400 `AccessDeniedException` with the fixed sentence naming
/// the operation the worker called — and the refusal carries nothing of the token, so it
/// cannot be used to probe which tokens exist.
#[tokio::test]
async fn a_callback_token_no_step_waits_for_is_refused_as_not_authorized() {
    let emulator = Emulator::new();

    // `CallbackToken` is `len 10..10, pattern ^[a-zA-Z0-9]+$` (smithy_query
    // operation=SendPipelineExecutionStepSuccess), so every row is exactly ten
    // alphanumeric characters and reaches the handler rather than the boundary validator.
    // They differ along character class: digits, lower case, upper case, mixed.
    let tokens = [
        ("all digits", "0123456789"),
        ("all lower case", "abcdefghij"),
        ("all upper case", "ABCDEFGHIJ"),
        ("mixed case and digits", "a1B2c3D4e5"),
    ];
    // The two halves of the callback contract, with what each sends beside the token: the
    // failure report also carries a `FailureReason`, which must not change the refusal.
    let operations: [(&str, Value); 3] = [
        ("SendPipelineExecutionStepSuccess", json!({})),
        ("SendPipelineExecutionStepFailure", json!({})),
        (
            "SendPipelineExecutionStepFailure",
            json!({ "FailureReason": "the worker gave up" }),
        ),
    ];

    for (operation, extra) in &operations {
        for (case, token) in tokens {
            for region in REGIONS {
                let case = format!("{operation} / {case} / {region}");
                let mut body = json!({ "CallbackToken": token });
                for (member, value) in extra.as_object().cloned().unwrap_or_default() {
                    body[member] = value;
                }
                let (status, refused) = emulator.call_in(region, operation, &body).await;
                assert_eq!(
                    (status, error_code(&refused).as_str()),
                    (400, "AccessDeniedException"),
                    "case {case:?}: expected 400 AccessDeniedException, got {status} with \
                     {refused}"
                );
                assert_eq!(
                    exact_member(&refused, "Message"),
                    format!(
                        "The provided callback token does not exist, or you are not authorized \
                         to call the {operation} operation on the pipeline execution associated \
                         with the token."
                    ),
                    "case {case:?}: the refusal must be the fixed sentence naming the operation \
                     called, got {refused}"
                );
                assert!(
                    !exact_member(&refused, "Message").contains(token),
                    "case {case:?}: the refusal must not quote the token back, got {refused}"
                );
            }
        }
    }
}
