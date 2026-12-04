// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for the BOUND on a model package's inference containers, on both
//! sides of the store: what a request may put into a model-package record, and what every
//! read-back of that record may report.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, so what
//! these tests exercise is what a real SDK client gets. The harness and the
//! create/describe helpers are reused from `model_package_registry`.
//!
//! The RULE, asserted over a TABLE of inputs rather than one recorded call:
//! `InferenceSpecification$Containers` and
//! `AdditionalInferenceSpecificationDefinition$Containers` are `@required` and target
//! `ModelPackageContainerDefinitionList`, bounded `@length(min: 1, max: 15)`
//! (`smithy_query(query="shape",shape="InferenceSpecification,ModelPackageContainerDefinitionList,AdditionalInferenceSpecificationDefinition")`),
//! so a zero-length container list is outside the modelled range on BOTH sides: a request
//! offering one is refused, so no stored record can hold one, and no projection of a stored
//! record may serialize one — a version that holds no inference specification carries no
//! `InferenceSpecification` member at all, through every reader that projects the record
//! (`DescribeModelPackage`, `BatchDescribeModelPackage`, the `Search` over `ModelPackage`
//! records, and `ListModelPackages`, whose summary models no such member).

use serde_json::{json, Value};

use service_com_amazonaws_sagemaker_sagemaker::state;

use crate::model_package_registry::{container, error_code, message, str_field, Emulator};

/// The group every registration below joins, so each one is a VERSIONED package — which is
/// what `BatchDescribeModelPackage` ("this action batch describes a list of versioned model
/// packages") and the group listing report.
const GROUP: &str = "container-bound";

/// The modelled minimum of `ModelPackageContainerDefinitionList`.
const MIN_CONTAINERS: usize = 1;

/// The modelled maximum of the same list.
const MAX_CONTAINERS: usize = 15;

/// An `InferenceSpecification` carrying `containers` containers.
fn inference_specification(containers: usize) -> Value {
    json!({"Containers": container_list(containers)})
}

/// A `ModelPackageContainerDefinitionList` of `containers` distinct containers.
fn container_list(containers: usize) -> Vec<Value> {
    (0..containers)
        .map(|index| container(&format!("123.dkr.ecr.us-east-1.amazonaws.com/image{index}:1")))
        .collect()
}

/// The three members `TrainingSpecification` marks required
/// (`smithy_query(query="shape",shape="TrainingSpecification")`), with one channel carrying
/// the members `ChannelSpecification` marks required — the minimum a `CreateAlgorithm` needs
/// beside the inference specification these cases are about.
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

/// Every operation that projects a stored model-package record.
#[derive(Debug, Clone, Copy)]
enum Reader {
    Describe,
    Batch,
    Search,
    List,
}

/// The readers each registration below is read through.
const READERS: &[Reader] = &[Reader::Describe, Reader::Batch, Reader::Search, Reader::List];

impl Reader {
    /// Whether this reader's answer shape declares an `InferenceSpecification` member at
    /// all: `ModelPackageSummary` — what `ListModelPackages` answers with — does not
    /// (`smithy_query(query="shape",shape="ModelPackageSummary")`).
    fn projects_the_member(self) -> bool {
        !matches!(self, Reader::List)
    }
}

/// The projection of the package `arn` names that `reader` answers with.
async fn read_through(emulator: &Emulator, case: &str, reader: Reader, arn: &str) -> Value {
    match reader {
        Reader::Describe => emulator.describe(case, arn).await,
        Reader::Batch => {
            let output = emulator
                .ok(
                    case,
                    "BatchDescribeModelPackage",
                    &json!({"ModelPackageArnList": [arn]}),
                )
                .await;
            output
                .get("ModelPackageSummaries")
                .and_then(Value::as_object)
                .and_then(|summaries| summaries.get(arn))
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: expected a summary for {arn}, got {output}"))
        }
        Reader::Search => {
            let output = emulator
                .ok(case, "Search", &json!({"Resource": "ModelPackage"}))
                .await;
            output
                .get("Results")
                .and_then(Value::as_array)
                .unwrap_or_else(|| panic!("case {case:?}: expected a Results list, got {output}"))
                .iter()
                .filter_map(|record| record.get("ModelPackage"))
                .find(|package| package.get("ModelPackageArn") == Some(&json!(arn)))
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: expected {arn} in the results, got {output}"))
        }
        Reader::List => {
            let output = emulator
                .ok(
                    case,
                    "ListModelPackages",
                    &json!({"ModelPackageGroupName": GROUP}),
                )
                .await;
            output
                .get("ModelPackageSummaryList")
                .and_then(Value::as_array)
                .unwrap_or_else(|| panic!("case {case:?}: expected a summary list, got {output}"))
                .iter()
                .find(|entry| entry.get("ModelPackageArn") == Some(&json!(arn)))
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: expected {arn} to be listed, got {output}"))
        }
    }
}

/// How many containers a projection's `InferenceSpecification` carries, or `None` when the
/// member is absent. Panics when the member is present without a `Containers` list, which
/// is a shape the model does not admit either.
fn reported_containers(case: &str, projected: &Value) -> Option<usize> {
    let specification = projected.get("InferenceSpecification")?;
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

/// Every answer, whatever the reader: nowhere in it is a container list zero-length.
fn no_zero_length_container_list(case: &str, reader: Reader, projected: &Value) {
    let rendered = projected.to_string();
    assert!(
        !rendered.contains("\"Containers\":[]"),
        "case {case:?} read through {reader:?}: no Containers list may be zero-length, got \
         {rendered}"
    );
}

/// One row: how a version is registered, and how many inference containers every reader
/// that projects the member must then report for it.
struct Row {
    case: &'static str,
    /// The members the registration carries beyond `ModelPackageGroupName`.
    extras: Value,
    /// The containers the projections must report, or `None` when the member must be absent.
    containers: Option<usize>,
}

/// RULE: no projection of a stored model-package record reports an `InferenceSpecification`
/// the record does not hold — the member is absent, never a specification with a zero-length
/// `Containers` list — and every reader that projects the member agrees with the others
/// about the package's own specification.
#[tokio::test]
async fn no_projection_reports_an_inference_specification_a_record_does_not_hold() {
    let emulator = Emulator::new();
    emulator.create_group(state::DEFAULT_REGION, GROUP).await;

    let rows = vec![
        Row {
            case: "registered with nothing but its group",
            extras: json!({}),
            containers: None,
        },
        Row {
            case: "a description but no inference specification",
            extras: json!({"ModelPackageDescription": "Détection ✓ 日本語"}),
            containers: None,
        },
        Row {
            // The sibling member a package can hold INSTEAD of an inference specification:
            // holding one is not holding the other.
            case: "additional inference specifications but no inference specification",
            extras: json!({"AdditionalInferenceSpecifications": [{
                "Name": "additional",
                "Containers": container_list(2),
            }]}),
            containers: None,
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
        },
        Row {
            case: "its own specification at the modelled minimum",
            extras: json!({"InferenceSpecification": inference_specification(MIN_CONTAINERS)}),
            containers: Some(MIN_CONTAINERS),
        },
        Row {
            case: "its own specification at the modelled maximum",
            extras: json!({"InferenceSpecification": inference_specification(MAX_CONTAINERS)}),
            containers: Some(MAX_CONTAINERS),
        },
    ];

    let mut arns = Vec::new();
    for row in &rows {
        let mut body = json!({"ModelPackageGroupName": GROUP});
        for (member, value) in row.extras.as_object().expect("the row's extras are members") {
            body[member] = value.clone();
        }
        arns.push(emulator.create(row.case, &body).await);
    }

    for (row, arn) in rows.iter().zip(&arns) {
        let case = row.case;
        for reader in READERS {
            let projected = read_through(&emulator, case, *reader, arn).await;
            assert_eq!(
                str_field(&projected, "ModelPackageArn"),
                *arn,
                "case {case:?} read through {reader:?}: expected the package's own ARN, got \
                 {projected}"
            );
            no_zero_length_container_list(case, *reader, &projected);
            let expected = if reader.projects_the_member() {
                row.containers
            } else {
                // A reader whose answer shape has no such member reports none for any
                // package, whatever that package holds.
                None
            };
            assert_eq!(
                reported_containers(case, &projected),
                expected,
                "case {case:?} read through {reader:?}: expected {expected:?} inference \
                 containers, got {projected}"
            );
        }

        // The readers that project the member project the SAME stored value, so a client
        // reading a package two ways sees one specification.
        let described = read_through(&emulator, case, Reader::Describe, arn).await;
        for reader in [Reader::Batch, Reader::Search] {
            let projected = read_through(&emulator, case, reader, arn).await;
            assert_eq!(
                projected.get("InferenceSpecification"),
                described.get("InferenceSpecification"),
                "case {case:?} read through {reader:?}: expected the described package's \
                 specification {:?}, got {:?}",
                described.get("InferenceSpecification"),
                projected.get("InferenceSpecification")
            );
        }
    }
}

/// One refused row: the operation, the body it sends, and the member path plus bound the
/// refusal is stated at.
struct Refused {
    case: &'static str,
    operation: &'static str,
    body: Value,
    path: &'static str,
    /// The bound the container list is outside of.
    minimum: bool,
}

/// RULE: a container list outside `ModelPackageContainerDefinitionList`'s modelled range is
/// refused at the boundary, wherever it sits and whichever operation carries it — so no
/// stored record can ever hold one — while a list inside the range is accepted and read
/// back.
#[tokio::test]
async fn a_container_list_outside_the_modelled_range_is_refused() {
    let emulator = Emulator::new();
    emulator.create_group(state::DEFAULT_REGION, GROUP).await;
    let arn = emulator
        .create(
            "the version an update is attempted against",
            &json!({"ModelPackageGroupName": GROUP}),
        )
        .await;

    // Rows differ along the bound broken (the minimum, the maximum), the member carrying
    // the list (an inference specification, one of the additional ones), the member's depth
    // in the request, and the operation (two creates and an update).
    let rows = vec![
        Refused {
            case: "a registration with no container at all",
            operation: "CreateModelPackage",
            body: json!({
                "ModelPackageGroupName": GROUP,
                "InferenceSpecification": inference_specification(0),
            }),
            path: "inferenceSpecification.containers",
            minimum: true,
        },
        Refused {
            case: "a registration one container past the maximum",
            operation: "CreateModelPackage",
            body: json!({
                "ModelPackageGroupName": GROUP,
                "InferenceSpecification": inference_specification(MAX_CONTAINERS + 1),
            }),
            path: "inferenceSpecification.containers",
            minimum: false,
        },
        Refused {
            case: "an additional specification with no container at all",
            operation: "CreateModelPackage",
            body: json!({
                "ModelPackageGroupName": GROUP,
                "AdditionalInferenceSpecifications": [{
                    "Name": "additional",
                    "Containers": [],
                }],
            }),
            // A list ELEMENT's member is addressed through the element: the list member,
            // the element's one-based position, `member`, then the member on it.
            path: "additionalInferenceSpecifications.1.member.containers",
            minimum: true,
        },
        Refused {
            case: "an update that would leave the version with no container",
            operation: "UpdateModelPackage",
            body: json!({
                "ModelPackageArn": arn,
                "InferenceSpecification": inference_specification(0),
            }),
            path: "inferenceSpecification.containers",
            minimum: true,
        },
        Refused {
            case: "an algorithm with no inference container at all",
            operation: "CreateAlgorithm",
            body: json!({
                "AlgorithmName": "no-container-algorithm",
                "TrainingSpecification": training_specification(),
                "InferenceSpecification": inference_specification(0),
            }),
            path: "inferenceSpecification.containers",
            minimum: true,
        },
    ];

    for row in &rows {
        let case = row.case;
        let (status, refused) = emulator.call(row.operation, &row.body).await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} with {refused}"
        );
        let stated = message(&refused);
        let requirement = if row.minimum {
            format!("Member must have length greater than or equal to {MIN_CONTAINERS}")
        } else {
            format!("Member must have length less than or equal to {MAX_CONTAINERS}")
        };
        assert!(
            stated.contains(&requirement),
            "case {case:?}: expected the refusal to state {requirement:?}, got {stated:?}"
        );
        assert!(
            stated.contains(row.path),
            "case {case:?}: expected the refusal stated at {:?}, got {stated:?}",
            row.path
        );
    }

    // The refusals changed nothing: the version an update was attempted against still holds
    // no inference specification, and reports none rather than an empty one.
    let described = read_through(&emulator, "after the refusals", Reader::Describe, &arn).await;
    assert_eq!(
        reported_containers("after the refusals", &described),
        None,
        "case \"after the refusals\": expected no InferenceSpecification member, got {described}"
    );

    // The control at the other side of each bound: a list inside the range is accepted by
    // the very same operations, and read back with the containers it carried.
    emulator
        .ok(
            "an update at the modelled minimum",
            "UpdateModelPackage",
            &json!({
                "ModelPackageArn": arn,
                "InferenceSpecification": inference_specification(MIN_CONTAINERS),
            }),
        )
        .await;
    let updated = read_through(&emulator, "after the update", Reader::Batch, &arn).await;
    assert_eq!(
        reported_containers("after the update", &updated),
        Some(MIN_CONTAINERS),
        "case \"after the update\": expected the stored container, got {updated}"
    );
    emulator
        .ok(
            "an algorithm at the modelled maximum",
            "CreateAlgorithm",
            &json!({
                "AlgorithmName": "full-container-algorithm",
                "TrainingSpecification": training_specification(),
                "InferenceSpecification": inference_specification(MAX_CONTAINERS),
            }),
        )
        .await;
    let algorithm = emulator
        .ok(
            "the algorithm read back",
            "DescribeAlgorithm",
            &json!({"AlgorithmName": "full-container-algorithm"}),
        )
        .await;
    assert_eq!(
        reported_containers("the algorithm read back", &algorithm),
        Some(MAX_CONTAINERS),
        "case \"the algorithm read back\": expected the stored containers, got {algorithm}"
    );
}
