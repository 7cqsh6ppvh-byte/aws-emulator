// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests: every read-back of ONE stored model-package record agrees about
//! the record's `InferenceSpecification`, and no read answers with a zero-length
//! `Containers` list.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, so what
//! these tests exercise is what a real SDK client gets. The harness and the
//! create/describe helpers are reused from `model_package_registry`, and the
//! specification builder from `batch_describe_model_package_inference_specification`.
//!
//! RULE under test: an inference specification's `Containers` is `@required` and bounded
//! `@length(min: 1, max: 15)` on both `InferenceSpecification` and
//! `AdditionalInferenceSpecificationDefinition`
//! (`smithy_query(query="shape",shape="InferenceSpecification,AdditionalInferenceSpecificationDefinition")`),
//! so a zero-length `Containers` list is outside the modelled range and no answer may
//! carry one: a read reports a specification only when the stored record holds one, and
//! omits the enclosing member entirely otherwise. The record has one value, so the
//! per-ARN summary of `BatchDescribeModelPackage`, the single-resource
//! `DescribeModelPackage` and the `Search` record all report that same value.
//!
//! The rows span what the rule generalises over: how many containers the stored
//! specification carries (both modelled bounds and one in between), which optional sibling
//! members it carries, whether the record holds an ADDITIONAL specification instead of one
//! of its own, and whether it holds any specification at all — including a version
//! registered with a description and nothing else.

use serde_json::{json, Value};

use crate::batch_describe_model_package_inference_specification::inference_specification;
use crate::model_package_registry::{container, str_field, Emulator};
use crate::service_resolved_members::{
    materialised_additional_inference_specifications, materialised_inference_specification,
};
use service_com_amazonaws_sagemaker_sagemaker::state;

/// An `AdditionalInferenceSpecificationDefinition` named `name`, carrying `containers`
/// containers — the two members that shape marks `@required`.
fn additional_specification(name: &str, containers: usize) -> Value {
    let mut specification = inference_specification(containers);
    specification["Name"] = json!(name);
    specification
}

/// The length of every `Containers` list anywhere inside `value`, collected into `found`.
///
/// Walks the WHOLE answer rather than one member, so an inference specification nested in
/// any reader's projection — the summary's, the described package's, the search record's,
/// and the additional specifications beside each of them — is checked by the same pass.
fn container_list_lengths(value: &Value, found: &mut Vec<usize>) {
    match value {
        Value::Object(members) => {
            for (member, nested) in members {
                if member == "Containers" {
                    if let Some(list) = nested.as_array() {
                        found.push(list.len());
                    }
                }
                container_list_lengths(nested, found);
            }
        }
        Value::Array(items) => {
            for item in items {
                container_list_lengths(item, found);
            }
        }
        _ => {}
    }
}

/// Assert that no `Containers` list in `answer` is zero-length, which the member's
/// `@length(min: 1, …)` puts outside the values this API can carry.
fn no_degenerate_container_list(case: &str, reader: &str, answer: &Value) {
    let mut lengths = Vec::new();
    container_list_lengths(answer, &mut lengths);
    assert!(
        lengths.iter().all(|length| *length >= 1),
        "case {case:?}: {reader} answered a zero-length Containers list, got lengths \
         {lengths:?} in {answer}"
    );
}

/// The `InferenceSpecification` a reader's projection carries, or `None` when the member is
/// absent. Panics when the member is present but carries no `Containers` list, which is the
/// shape the rule forbids.
fn reported_specification(case: &str, reader: &str, projection: &Value) -> Option<Value> {
    let specification = projection.get("InferenceSpecification")?;
    assert!(
        specification
            .get("Containers")
            .and_then(Value::as_array)
            .is_some_and(|containers| !containers.is_empty()),
        "case {case:?}: {reader} reported a present InferenceSpecification without at least \
         one container, got {specification}"
    );
    Some(specification.clone())
}

/// The `ModelPackageSummaries` entry for `arn`.
fn summary(case: &str, output: &Value, arn: &str) -> Value {
    output
        .get("ModelPackageSummaries")
        .and_then(Value::as_object)
        .and_then(|summaries| summaries.get(arn))
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a summary keyed by {arn} in {output}"))
}

/// The `Search` record for the model package at `arn`, read out of one answer covering
/// every stored package.
fn search_record(case: &str, answered: &Value, arn: &str) -> Value {
    answered
        .get("Results")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a Results list, got {answered}"))
        .iter()
        .filter_map(|record| record.get("ModelPackage"))
        .find(|package| str_field(package, "ModelPackageArn") == arn)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a ModelPackage record for {arn} in {answered}"))
}

/// One row of the table: how a version is registered, and how many inference containers
/// every reader must then report for it.
struct Row {
    case: &'static str,
    /// The members the registration carries beyond `ModelPackageGroupName`.
    extras: Value,
    /// The number of containers the record's own `InferenceSpecification` must carry, or
    /// `None` when the member must be absent from every read of it.
    containers: Option<usize>,
}

/// RULE: a model package's `InferenceSpecification` is reported by every read of the record
/// exactly when the record holds one, with the same value, and a record holding none carries
/// no `InferenceSpecification` member at all in any read — never a zero-length `Containers`
/// list, which the member's modelled minimum of one entry excludes.
#[tokio::test]
async fn every_read_of_a_model_package_reports_the_same_inference_specification() {
    let emulator = Emulator::new();
    let group = "read-backs";
    emulator.create_group(state::DEFAULT_REGION, group).await;

    let rows = vec![
        Row {
            case: "registered with nothing but its group",
            extras: json!({}),
            containers: None,
        },
        Row {
            case: "a description and no inference specification",
            extras: json!({"ModelPackageDescription": "Modèle ✓ 日本語"}),
            containers: None,
        },
        Row {
            case: "an additional specification but none of its own",
            extras: json!({
                "AdditionalInferenceSpecifications": [additional_specification("extra", 1)],
            }),
            containers: None,
        },
        Row {
            case: "one container, the modelled minimum",
            extras: json!({"InferenceSpecification": inference_specification(1)}),
            containers: Some(1),
        },
        Row {
            case: "two containers beside an additional specification",
            extras: json!({
                "InferenceSpecification": inference_specification(2),
                "AdditionalInferenceSpecifications": [
                    additional_specification("extra", 3),
                    additional_specification("another", 1),
                ],
            }),
            containers: Some(2),
        },
        Row {
            case: "fifteen containers, the modelled maximum",
            extras: json!({"InferenceSpecification": inference_specification(15)}),
            containers: Some(15),
        },
        Row {
            case: "one container and the optional sibling members",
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
        },
    ];

    let mut arns = Vec::new();
    for row in &rows {
        let mut body = json!({"ModelPackageGroupName": group});
        for (member, value) in row.extras.as_object().expect("the row's extras are members") {
            body[member] = value.clone();
        }
        arns.push(emulator.create(row.case, &body).await);
    }

    let batch = emulator
        .ok(
            "every registered version",
            "BatchDescribeModelPackage",
            &json!({"ModelPackageArnList": arns}),
        )
        .await;
    let searched = emulator
        .ok(
            "every registered version",
            "Search",
            &json!({"Resource": "ModelPackage"}),
        )
        .await;
    no_degenerate_container_list("every registered version", "BatchDescribeModelPackage", &batch);
    no_degenerate_container_list("every registered version", "Search", &searched);

    for (row, arn) in rows.iter().zip(&arns) {
        let case = row.case;
        let summarised = summary(case, &batch, arn);
        let described = emulator.describe(case, arn).await;
        let record = search_record(case, &searched, arn);
        no_degenerate_container_list(case, "DescribeModelPackage", &described);

        // Every reader reports the member exactly when the record holds a specification.
        for (reader, projection) in [
            ("BatchDescribeModelPackage", &summarised),
            ("DescribeModelPackage", &described),
            ("Search", &record),
        ] {
            let reported = reported_specification(case, reader, projection);
            assert_eq!(
                reported
                    .as_ref()
                    .and_then(|specification| specification.get("Containers"))
                    .and_then(Value::as_array)
                    .map(Vec::len),
                row.containers,
                "case {case:?}: expected {reader} to report {:?} inference containers, got \
                 {projection}",
                row.containers
            );
        }

        // And they report the SAME value: the readers are three projections of one record,
        // not three copies of it.
        assert_eq!(
            reported_specification(case, "DescribeModelPackage", &described),
            reported_specification(case, "BatchDescribeModelPackage", &summarised),
            "case {case:?}: expected the summary and the described package to agree, got \
             {summarised} and {described}"
        );
        assert_eq!(
            reported_specification(case, "Search", &record),
            reported_specification(case, "DescribeModelPackage", &described),
            "case {case:?}: expected the search record and the described package to agree, \
             got {record} and {described}"
        );

        // The reported value is the one the registration stored, materialised the way
        // every other read of this record reports it.
        let sent = row.extras.get("InferenceSpecification");
        assert_eq!(
            reported_specification(case, "DescribeModelPackage", &described).as_ref(),
            sent.map(materialised_inference_specification).as_ref(),
            "case {case:?}: expected the stored specification to be replayed, got {described}"
        );
        let sent_additional = row.extras.get("AdditionalInferenceSpecifications");
        assert_eq!(
            described.get("AdditionalInferenceSpecifications"),
            sent_additional
                .map(materialised_additional_inference_specifications)
                .as_ref(),
            "case {case:?}: expected the stored additional specifications to be replayed, \
             got {described}"
        );
    }

    // Reading changes nothing a later caller sees: the same batch answers the same way.
    let again = emulator
        .ok(
            "the same batch again",
            "BatchDescribeModelPackage",
            &json!({"ModelPackageArnList": arns}),
        )
        .await;
    assert_eq!(
        again, batch,
        "case \"the same batch again\": a batch read must not change what it reports, got \
         {again} after {batch}"
    );
}
