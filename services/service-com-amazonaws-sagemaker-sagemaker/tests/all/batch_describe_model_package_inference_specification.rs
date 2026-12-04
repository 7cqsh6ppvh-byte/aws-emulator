// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for the `InferenceSpecification` member of a
//! `BatchDescribeModelPackage` summary.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, so what
//! these tests exercise is what a real SDK client gets.
//!
//! RULE under test: a summary reports `InferenceSpecification` only when the stored model
//! package actually holds an inference specification; a version holding none carries NO
//! `InferenceSpecification` member at all. `InferenceSpecification$Containers` is
//! `@required` and bounded `@length(min: 1, max: 15)`
//! (`smithy_query(query="shape",shape="InferenceSpecification")`), so a zero-length
//! `Containers` list is outside the modelled range and no answer may carry one — the
//! enclosing member is absent instead.
//!
//! The rows span what the rule generalises over: how many containers the stored
//! specification carries (both modelled bounds), which optional sibling members it
//! carries, where the specification comes from (the package's own, or the source
//! algorithm's), and whether the package holds one at all — including a version that
//! acquires one only later, through `UpdateModelPackage`.
//!
//! The harness and the create/describe helpers are reused from `model_package_registry`.

use serde_json::{json, Value};

use service_com_amazonaws_sagemaker_sagemaker::state;

use crate::model_package_registry::{container, expected_arn, str_field, Emulator};

/// An `InferenceSpecification` carrying `containers` containers.
pub(crate) fn inference_specification(containers: usize) -> Value {
    let containers: Vec<Value> = (0..containers)
        .map(|index| container(&format!("123.dkr.ecr.us-east-1.amazonaws.com/image{index}:1")))
        .collect();
    json!({"Containers": containers})
}

/// The three members `TrainingSpecification` marks required
/// (`smithy_query(query="shape",shape="TrainingSpecification")`), with one channel carrying
/// the members `ChannelSpecification` marks required — the minimum a `CreateAlgorithm` needs
/// beside the inference specification these cases read back through a model package.
fn training_specification() -> Value {
    json!({
        "TrainingImage": "123.dkr.ecr.us-east-1.amazonaws.com/training:1",
        "SupportedTrainingInstanceTypes": ["ml.m5.large"],
        "TrainingChannels": [{
            "Name": "train",
            "SupportedContentTypes": ["text/csv"],
            "SupportedInputModes": ["File"],
        }],
    })
}

/// Batch describe `arns`, requiring the request itself to answer 200.
async fn batch_describe(emulator: &Emulator, case: &str, arns: &[String]) -> Value {
    emulator
        .ok(
            case,
            "BatchDescribeModelPackage",
            &json!({"ModelPackageArnList": arns}),
        )
        .await
}

/// The `ModelPackageSummaries` entry for `arn`.
fn summary(output: &Value, case: &str, arn: &str) -> Value {
    output
        .get("ModelPackageSummaries")
        .and_then(Value::as_object)
        .and_then(|summaries| summaries.get(arn))
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a summary keyed by {arn} in {output}"))
}

/// How many containers a summary's `InferenceSpecification` carries, or `None` when the
/// member is absent. Panics when the member is present but malformed, which is the shape
/// the rule forbids.
pub(crate) fn reported_containers(case: &str, summary: &Value) -> Option<usize> {
    let specification = summary.get("InferenceSpecification")?;
    let containers = specification
        .get("Containers")
        .and_then(Value::as_array)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: a present InferenceSpecification carries a Containers list, \
                 got {specification}"
            )
        });
    Some(containers.len())
}

/// One row of the projection table: how a version is registered, and how many inference
/// containers the summary must then report for it.
struct Row {
    case: &'static str,
    /// The members the registration carries beyond `ModelPackageGroupName`.
    extras: Value,
    /// The number of containers the summary's `InferenceSpecification` must carry, or
    /// `None` when the member must be absent altogether.
    containers: Option<usize>,
    /// Whether the registration carried an `InferenceSpecification` of its own, so the
    /// single-resource read must report the very same value.
    own_specification: bool,
}

/// RULE: `BatchDescribeModelPackage` reports `InferenceSpecification` for a summarised
/// version exactly when the stored package holds one — its own, or the one of the source
/// algorithm it names — and omits the member entirely for a version that holds none, never
/// answering with a zero-length `Containers` list.
#[tokio::test]
async fn a_summary_reports_an_inference_specification_only_when_the_version_holds_one() {
    let emulator = Emulator::new();
    let group = "projection";
    emulator.create_group(state::DEFAULT_REGION, group).await;

    // An algorithm this account holds, with an inference specification of its own: the
    // specification that applies to a package registered FROM it.
    emulator
        .ok(
            "the source algorithm",
            "CreateAlgorithm",
            &json!({
                "AlgorithmName": "source-algorithm",
                "TrainingSpecification": training_specification(),
                "InferenceSpecification": inference_specification(2),
            }),
        )
        .await;

    let rows = vec![
        Row {
            case: "registered without an inference specification",
            extras: json!({}),
            containers: None,
            own_specification: false,
        },
        Row {
            case: "a description but no inference specification",
            extras: json!({"ModelPackageDescription": "Détection ✓ 日本語"}),
            containers: None,
            own_specification: false,
        },
        Row {
            case: "one container, the modelled minimum",
            extras: json!({"InferenceSpecification": inference_specification(1)}),
            containers: Some(1),
            own_specification: true,
        },
        Row {
            case: "three containers",
            extras: json!({"InferenceSpecification": inference_specification(3)}),
            containers: Some(3),
            own_specification: true,
        },
        Row {
            case: "fifteen containers, the modelled maximum",
            extras: json!({"InferenceSpecification": inference_specification(15)}),
            containers: Some(15),
            own_specification: true,
        },
        Row {
            case: "a specification carrying its optional sibling members",
            extras: json!({"InferenceSpecification": {
                "Containers": [container("123.dkr.ecr.us-east-1.amazonaws.com/sibling:1")],
                // The members `InferenceSpecification` declares beside `Containers`
                // (`smithy_query(query="shape",shape="InferenceSpecification")`).
                "SupportedTransformInstanceTypes": ["ml.m5.large"],
                "SupportedRealtimeInferenceInstanceTypes": ["ml.m5.large"],
                "SupportedContentTypes": ["text/csv"],
                "SupportedResponseMIMETypes": ["application/json"],
            }}),
            containers: Some(1),
            own_specification: true,
        },
        Row {
            case: "registered from a source algorithm this account holds",
            extras: json!({"SourceAlgorithmSpecification": {
                "SourceAlgorithms": [{
                    "AlgorithmName": "source-algorithm",
                    "ModelDataUrl": "s3://models/artifact.tar.gz",
                }],
            }}),
            // The algorithm's own specification, which carries two containers.
            containers: Some(2),
            own_specification: false,
        },
        Row {
            case: "registered from a source algorithm this account does not hold",
            extras: json!({"SourceAlgorithmSpecification": {
                "SourceAlgorithms": [{
                    "AlgorithmName": "absent-algorithm",
                    "ModelDataUrl": "s3://models/artifact.tar.gz",
                }],
            }}),
            containers: None,
            own_specification: false,
        },
    ];

    let mut arns = Vec::new();
    for row in &rows {
        let mut body = json!({"ModelPackageGroupName": group});
        for (key, value) in row.extras.as_object().expect("the row's extras are members") {
            body[key] = value.clone();
        }
        arns.push(emulator.create(row.case, &body).await);
    }

    let output = batch_describe(&emulator, "every registered version", &arns).await;
    // No answer carries a zero-length `Containers` list anywhere: the member bounded at a
    // minimum of one entry is either absent or populated.
    let body = output.to_string();
    assert!(
        !body.contains("\"Containers\":[]"),
        "case \"every registered version\": no Containers list may be zero-length, got {body}"
    );

    for (index, (row, arn)) in rows.iter().zip(&arns).enumerate() {
        let case = row.case;
        let version = i64::try_from(index + 1).expect("the row index fits an i64");
        let summarised = summary(&output, case, arn);

        assert_eq!(
            str_field(&summarised, "ModelPackageArn"),
            expected_arn(state::DEFAULT_REGION, &format!("{group}/{version}")),
            "case {case:?}: expected the package's own ARN, got {summarised}"
        );
        assert_eq!(
            reported_containers(case, &summarised),
            row.containers,
            "case {case:?}: expected {:?} inference containers, got {summarised}",
            row.containers
        );

        // The single-resource read agrees about the package's own specification: the
        // summary is a projection of the stored record, not a second copy of it.
        let described = emulator.describe(case, arn).await;
        if row.own_specification {
            assert_eq!(
                described.get("InferenceSpecification"),
                summarised.get("InferenceSpecification"),
                "case {case:?}: expected the summary's specification to equal the described \
                 package's, got {:?} and {:?}",
                summarised.get("InferenceSpecification"),
                described.get("InferenceSpecification")
            );
        } else {
            assert!(
                described.get("InferenceSpecification").is_none(),
                "case {case:?}: a package holding no specification of its own reports none, \
                 got {described}"
            );
        }
    }

    // Reading changes nothing a later caller sees: the same batch answers the same way.
    let again = batch_describe(&emulator, "the same batch again", &arns).await;
    assert_eq!(
        again, output,
        "case \"the same batch again\": a batch read must not change what it reports, got \
         {again} after {output}"
    );
}

/// RULE: the member follows the STORED package, so a version registered without an
/// inference specification carries no `InferenceSpecification` until an update gives it
/// one, and carries it from then on.
#[tokio::test]
async fn the_member_appears_once_the_stored_version_holds_a_specification() {
    let emulator = Emulator::new();
    emulator.create_group(state::DEFAULT_REGION, "updated").await;
    let arn = emulator
        .create(
            "a version registered without one",
            &json!({"ModelPackageGroupName": "updated"}),
        )
        .await;

    let before = batch_describe(
        &emulator,
        "before the update",
        std::slice::from_ref(&arn),
    )
    .await;
    let summarised = summary(&before, "before the update", &arn);
    assert_eq!(
        reported_containers("before the update", &summarised),
        None,
        "case \"before the update\": expected no InferenceSpecification member, got {summarised}"
    );

    emulator
        .ok(
            "the update that gives it one",
            "UpdateModelPackage",
            &json!({
                "ModelPackageArn": arn,
                "InferenceSpecification": inference_specification(2),
            }),
        )
        .await;

    let after = batch_describe(&emulator, "after the update", std::slice::from_ref(&arn)).await;
    let summarised = summary(&after, "after the update", &arn);
    assert_eq!(
        reported_containers("after the update", &summarised),
        Some(2),
        "case \"after the update\": expected the two containers the update stored, got \
         {summarised}"
    );
    let described = emulator.describe("after the update", &arn).await;
    assert_eq!(
        described.get("InferenceSpecification"),
        summarised.get("InferenceSpecification"),
        "case \"after the update\": expected the summary and the described package to agree, \
         got {:?} and {:?}",
        summarised.get("InferenceSpecification"),
        described.get("InferenceSpecification")
    );
}
