// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for the SHAPE every read-back of an `InferenceSpecification`
//! answers with, across the reads that project one off a stored record.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, so what
//! these tests exercise is what a real SDK client gets.
//!
//! RULE under test: a read-back reports `InferenceSpecification` only when the record it
//! projects holds one carrying at least one container, and omits the member entirely
//! otherwise — no answer carries a `Containers` list of zero length.
//! `InferenceSpecification$Containers` is `@required` and bounded `@length(min: 1, max: 15)`
//! (`smithy_query(query="shape",shape="InferenceSpecification")`), so a zero-length list is
//! outside the modelled range: it is neither a value a response may carry nor one a request
//! may store, which is why the boundary refuses a create or an update that sends one.
//!
//! The rows span what the rule generalises over: which read-back answers
//! (`DescribeModelPackage`, `BatchDescribeModelPackage`, `Search` over `ModelPackage`,
//! `DescribeAlgorithm`), where the reported specification comes from (the record's own, the
//! source algorithm's, none at all), and how many containers it carries — both modelled
//! bounds.
//!
//! The harness, the create/describe helpers and the two `InferenceSpecification` helpers are
//! reused from `model_package_registry`, `image_digest_round_trip` and
//! `batch_describe_model_package_inference_specification`.

use serde_json::{json, Value};

use service_com_amazonaws_sagemaker_sagemaker::state;

use crate::batch_describe_model_package_inference_specification::{
    inference_specification, reported_containers,
};
use crate::image_digest_round_trip::training_specification;
use crate::model_package_registry::{error_code, message, str_field, Emulator};
use crate::rejection_fidelity::{clause, length_at_least, violations};

/// Every path of `body` at which a `Containers` member is a zero-length list, i.e. every
/// place the answer is outside the member's modelled range.
fn empty_container_lists(path: &str, body: &Value, found: &mut Vec<String>) {
    match body {
        Value::Object(members) => {
            for (member, value) in members {
                let child = format!("{path}.{member}");
                if member == "Containers" && value.as_array().is_some_and(|list| list.is_empty()) {
                    found.push(child.clone());
                }
                empty_container_lists(&child, value, found);
            }
        }
        Value::Array(elements) => {
            for (index, element) in elements.iter().enumerate() {
                empty_container_lists(&format!("{path}[{index}]"), element, found);
            }
        }
        _ => {}
    }
}

/// Require that `body` carries no zero-length `Containers` list anywhere.
fn no_degenerate_containers(case: &str, read_back: &str, body: &Value) {
    let mut found = Vec::new();
    empty_container_lists("$", body, &mut found);
    assert!(
        found.is_empty(),
        "case {case:?}: {read_back} may carry no zero-length Containers list, got one at \
         {found:?} in {body}"
    );
}

/// The `BatchDescribeModelPackage` summary for `arn`.
async fn summary(emulator: &Emulator, case: &str, arn: &str) -> Value {
    let output = emulator
        .ok(
            case,
            "BatchDescribeModelPackage",
            &json!({"ModelPackageArnList": [arn]}),
        )
        .await;
    no_degenerate_containers(case, "a BatchDescribeModelPackage answer", &output);
    output
        .get("ModelPackageSummaries")
        .and_then(Value::as_object)
        .and_then(|summaries| summaries.get(arn))
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a summary keyed by {arn} in {output}"))
}

/// The `SearchRecord$ModelPackage` entity `Search` reports for `arn`.
async fn searched(emulator: &Emulator, case: &str, arn: &str) -> Value {
    let output = emulator
        .ok(case, "Search", &json!({"Resource": "ModelPackage"}))
        .await;
    no_degenerate_containers(case, "a Search answer", &output);
    output
        .get("Results")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a Results list, got {output}"))
        .iter()
        .filter_map(|record| record.get("ModelPackage"))
        .find(|package| package.get("ModelPackageArn").and_then(Value::as_str) == Some(arn))
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a ModelPackage record for {arn}"))
}

/// One row: how a version is registered, how many containers the reads of the record's OWN
/// specification must report, and how many the batch summary must report — which falls back
/// to the source algorithm's specification when the package holds none of its own.
struct Row {
    case: &'static str,
    /// The members the registration carries beyond `ModelPackageGroupName`.
    extras: Value,
    /// Containers `DescribeModelPackage` and `Search` must report, or `None` when the
    /// member must be absent from both.
    own: Option<usize>,
    /// Containers the `BatchDescribeModelPackage` summary must report, or `None` when the
    /// member must be absent from it.
    summary: Option<usize>,
}

/// RULE: every read-back of a model package reports `InferenceSpecification` exactly when
/// the record it projects holds one with at least one container, and never answers with a
/// zero-length `Containers` list.
#[tokio::test]
async fn every_model_package_read_back_agrees_about_the_inference_specification() {
    let emulator = Emulator::new();
    let group = "read-backs";
    emulator.create_group(state::DEFAULT_REGION, group).await;

    // Two algorithms this account holds: one carrying an inference specification of its
    // own, one carrying none — the specification a package registered FROM each inherits.
    emulator
        .ok(
            "the algorithm with a specification",
            "CreateAlgorithm",
            &json!({
                "AlgorithmName": "with-specification",
                "TrainingSpecification": training_specification(
                    "123.dkr.ecr.us-east-1.amazonaws.com/training:1",
                    None,
                ),
                "InferenceSpecification": inference_specification(2),
            }),
        )
        .await;
    emulator
        .ok(
            "the algorithm without one",
            "CreateAlgorithm",
            &json!({
                "AlgorithmName": "without-specification",
                "TrainingSpecification": training_specification(
                    "123.dkr.ecr.us-east-1.amazonaws.com/training:2",
                    None,
                ),
            }),
        )
        .await;

    /// A `SourceAlgorithmSpecification` naming `algorithm`.
    fn from_algorithm(algorithm: &str) -> Value {
        json!({"SourceAlgorithmSpecification": {
            "SourceAlgorithms": [{
                "AlgorithmName": algorithm,
                "ModelDataUrl": "s3://models/artifact.tar.gz",
            }],
        }})
    }

    let rows = vec![
        Row {
            case: "registered without an inference specification",
            extras: json!({}),
            own: None,
            summary: None,
        },
        Row {
            case: "a description but no inference specification",
            extras: json!({"ModelPackageDescription": "Détection ✓ 日本語"}),
            own: None,
            summary: None,
        },
        Row {
            case: "one container, the modelled minimum",
            extras: json!({"InferenceSpecification": inference_specification(1)}),
            own: Some(1),
            summary: Some(1),
        },
        Row {
            case: "fifteen containers, the modelled maximum",
            extras: json!({"InferenceSpecification": inference_specification(15)}),
            own: Some(15),
            summary: Some(15),
        },
        Row {
            case: "registered from an algorithm that holds a specification",
            extras: from_algorithm("with-specification"),
            // The package itself holds none, so only the batch read — which falls back to
            // the named algorithm's registry entry — reports one.
            own: None,
            summary: Some(2),
        },
        Row {
            case: "registered from an algorithm that holds none",
            extras: from_algorithm("without-specification"),
            own: None,
            summary: None,
        },
        Row {
            case: "registered from an algorithm this account does not hold",
            extras: from_algorithm("absent-algorithm"),
            own: None,
            summary: None,
        },
    ];

    for row in &rows {
        let case = row.case;
        let mut body = json!({"ModelPackageGroupName": group});
        for (member, value) in row.extras.as_object().expect("the row's extras are members") {
            body[member] = value.clone();
        }
        let arn = emulator.create(case, &body).await;

        let described = emulator.describe(case, &arn).await;
        no_degenerate_containers(case, "a DescribeModelPackage answer", &described);
        assert_eq!(
            reported_containers(case, &described),
            row.own,
            "case {case:?}: expected DescribeModelPackage to report {:?} containers, got \
             {described}",
            row.own
        );

        let found = searched(&emulator, case, &arn).await;
        assert_eq!(
            found.get("InferenceSpecification"),
            described.get("InferenceSpecification"),
            "case {case:?}: expected Search and DescribeModelPackage to report the same \
             specification, got {:?} and {:?}",
            found.get("InferenceSpecification"),
            described.get("InferenceSpecification")
        );

        let summarised = summary(&emulator, case, &arn).await;
        assert_eq!(
            str_field(&summarised, "ModelPackageArn"),
            arn,
            "case {case:?}: expected the summary of {arn}, got {summarised}"
        );
        assert_eq!(
            reported_containers(case, &summarised),
            row.summary,
            "case {case:?}: expected the batch summary to report {:?} containers, got \
             {summarised}",
            row.summary
        );
    }
}

/// RULE: the same shape holds for the algorithm read-back, whose `InferenceSpecification` is
/// the record's own: present with the containers the create stored, absent for an algorithm
/// registered without one.
#[tokio::test]
async fn an_algorithm_read_back_reports_only_a_specification_it_holds() {
    let emulator = Emulator::new();

    // Rows differ along whether the create carried a specification at all and how many
    // containers it carried, at both modelled bounds.
    let rows: Vec<(&str, Option<usize>)> = vec![
        ("without-one", None),
        ("one-container", Some(1)),
        ("fifteen-containers", Some(15)),
    ];

    for (name, containers) in rows {
        let mut body = json!({
            "AlgorithmName": name,
            "TrainingSpecification": training_specification(
                "123.dkr.ecr.us-east-1.amazonaws.com/training:1",
                None,
            ),
        });
        if let Some(containers) = containers {
            body["InferenceSpecification"] = inference_specification(containers);
        }
        emulator.ok(name, "CreateAlgorithm", &body).await;

        let described = emulator
            .ok(name, "DescribeAlgorithm", &json!({"AlgorithmName": name}))
            .await;
        no_degenerate_containers(name, "a DescribeAlgorithm answer", &described);
        assert_eq!(
            reported_containers(name, &described),
            containers,
            "case {name:?}: expected {containers:?} inference containers, got {described}"
        );
    }
}

/// RULE: a zero-length `Containers` list is outside the member's modelled range on the way
/// IN as well, so no record can come to hold one: a create or an update that sends one is
/// refused with the service's own 400 `ValidationException` naming the member and its bound.
#[tokio::test]
async fn a_zero_length_containers_list_is_refused_at_the_boundary() {
    let emulator = Emulator::new();
    emulator.create_group(state::DEFAULT_REGION, "refusals").await;
    let arn = emulator
        .create(
            "the package an update is refused against",
            &json!({"ModelPackageGroupName": "refusals"}),
        )
        .await;

    // Rows: the member bounded `@length(min: 1)` sent empty on each write that can carry
    // one, at both depths it occurs at — directly under the request member, and inside an
    // element of `AdditionalInferenceSpecifications`.
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "a registration whose specification carries no container",
            "CreateModelPackage",
            json!({
                "ModelPackageGroupName": "refusals",
                "InferenceSpecification": {"Containers": []},
            }),
            clause(
                "[]",
                "inferenceSpecification.containers",
                &length_at_least(1),
            ),
        ),
        (
            "an update whose specification carries no container",
            "UpdateModelPackage",
            json!({
                "ModelPackageArn": arn,
                "InferenceSpecification": {"Containers": []},
            }),
            clause(
                "[]",
                "inferenceSpecification.containers",
                &length_at_least(1),
            ),
        ),
        (
            "an algorithm whose specification carries no container",
            "CreateAlgorithm",
            json!({
                "AlgorithmName": "refused-algorithm",
                "TrainingSpecification": training_specification(
                    "123.dkr.ecr.us-east-1.amazonaws.com/training:1",
                    None,
                ),
                "InferenceSpecification": {"Containers": []},
            }),
            clause(
                "[]",
                "inferenceSpecification.containers",
                &length_at_least(1),
            ),
        ),
        (
            "an additional specification carrying no container",
            "CreateModelPackage",
            json!({
                "ModelPackageGroupName": "refusals",
                "AdditionalInferenceSpecifications": [{
                    "Name": "extra",
                    "Containers": [],
                }],
            }),
            // A list element's path is the member, the element's ONE-based position and
            // the list's `member` segment, then the member inside that element.
            clause(
                "[]",
                "additionalInferenceSpecifications.1.member.containers",
                &length_at_least(1),
            ),
        ),
    ];

    for (case, target, body, expected) in rows {
        let (status, refused) = emulator.call(target, &body).await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} with {refused}"
        );
        let expected = violations(&[expected]);
        assert_eq!(
            message(&refused),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            message(&refused)
        );
    }

    // Nothing the refusals named was stored: the package still holds no specification.
    let described = emulator.describe("after the refusals", &arn).await;
    assert!(
        described.get("InferenceSpecification").is_none(),
        "case \"after the refusals\": the refused updates stored nothing, got {described}"
    );
    assert!(
        described
            .get("AdditionalInferenceSpecifications")
            .is_none(),
        "case \"after the refusals\": the refused registration stored nothing, got {described}"
    );
}
