// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for the POSITIONS a built-in algorithm's published metric set keeps in
//! `DescribeTrainingJob`'s `AlgorithmSpecification.MetricDefinitions`.
//!
//! That member targets `MetricDefinitionList`, a Smithy `list` (`@length 0..40`, no
//! `@uniqueItems`), so a client addresses its entries POSITIONALLY: index 3 of one read has to be
//! index 3 of the next (`smithy_query(query="shape",shape="AlgorithmSpecification,
//! MetricDefinitionList")`). The set itself is a property of the ALGORITHM the job's image names,
//! so the sequence a read answers with may not move between reads of one job, nor between two
//! jobs on that algorithm's image.
//!
//! WHICH metrics each published algorithm is reported with, and the expressions that read them,
//! are `tests/all/training_job_built_in_algorithm_image.rs` and
//! `tests/all/training_job_algorithm_image_detail.rs`; a set the REQUEST states is
//! `tests/all/training_job_metric_definition_read_back.rs`. What those suites do not hold is the
//! sequence staying put, which is this file's one rule — a set materialised from an unordered
//! container, or resolved afresh per read, satisfies them and fails here. The CONTENT expectation
//! deliberately stays in those suites, so the sequences below are compared against the first
//! answer rather than against a written-out list; the one claim this file makes about the order
//! itself is that it is not the order a sort by `Name` answers with.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`, `awsJson1_1`)
//! through the same `MultiServiceRouter` the production router uses, on the harness
//! `tests/all/inference_deployment_lifecycle.rs` owns.

use serde_json::{json, Value};

use crate::inference_deployment_lifecycle::Emulator;
use crate::training_job_admission::training_body;
use crate::training_job_algorithm_image_detail::{image_path, specification};

/// The `{Name, Regex}` entries a describe reports under
/// `AlgorithmSpecification.MetricDefinitions`, in the ORDER it reports them.
fn metric_sequence(case: &str, described: &Value) -> Vec<(String, String)> {
    let reported = described
        .pointer("/AlgorithmSpecification/MetricDefinitions")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected MetricDefinitions in {described}"));
    assert!(
        !reported.is_empty(),
        "case {case:?}: an algorithm that publishes a set publishes at least one metric, got \
         {described}"
    );
    reported
        .iter()
        .map(|entry| {
            let name = entry.get("Name").and_then(Value::as_str).unwrap_or_else(|| {
                panic!("case {case:?}: MetricDefinition.Name is required, got {entry}")
            });
            let regex = entry.get("Regex").and_then(Value::as_str).unwrap_or_else(|| {
                panic!("case {case:?}: MetricDefinition.Regex is required, got {entry}")
            });
            (name.to_string(), regex.to_string())
        })
        .collect()
}

/// Assert `reported` holds the same entry at the same index as `expected`, naming the index that
/// moved.
fn assert_same_positions(
    case: &str,
    expected: &[(String, String)],
    reported: &[(String, String)],
) {
    assert_eq!(
        reported.len(),
        expected.len(),
        "case {case:?}: expected {} entries, got {reported:?}",
        expected.len()
    );
    for (at, (entry, want)) in reported.iter().zip(expected).enumerate() {
        assert_eq!(
            entry, want,
            "case {case:?}: expected {want:?} at index {at}, got {entry:?}"
        );
    }
}

/// Create the training job `name` on the image `image`, with `extra` members overriding what the
/// shared body states, then read it back and answer the sequence it reports.
async fn created_sequence(
    emulator: &Emulator,
    case: &str,
    name: &str,
    image: &str,
    extra: &Value,
) -> Vec<(String, String)> {
    let mut body = training_body(name, specification(image), "s3://demo/output/");
    for (member, value) in extra.as_object().into_iter().flatten() {
        body[member.as_str()] = value.clone();
    }
    emulator.ok("CreateTrainingJob", &body).await;
    let described = emulator
        .ok("DescribeTrainingJob", &json!({ "TrainingJobName": name }))
        .await;
    metric_sequence(case, &described)
}

/// RULE: the published metric set is an ordered sequence belonging to the algorithm the image
/// names, so its entries keep their indices — on every read of one job, and across jobs on that
/// algorithm's image whatever else the request carries and whatever else the store has since
/// gained.
#[tokio::test]
async fn the_published_metric_sequence_keeps_its_positions_across_reads_and_jobs() {
    // One store for every job below, so a later job and a later read are taken against a store
    // that has since changed.
    let emulator = Emulator::new();

    let linear = format!(
        "{}:1",
        image_path("433757028032", "us-west-2", "linear-learner")
    );
    let trees = format!("{}:1", image_path("433757028032", "us-west-2", "xgboost"));
    let first_linear = created_sequence(
        &emulator,
        "the linear models algorithm's published image",
        "positions-linear",
        &linear,
        &json!({}),
    )
    .await;
    let first_trees = created_sequence(
        &emulator,
        "the gradient-boosted tree algorithm's published image",
        "positions-trees",
        &trees,
        &json!({}),
    )
    .await;
    // Each algorithm publishes its own metrics, so the two sequences are not one shared list —
    // which is what makes the comparisons below about the algorithm rather than about a constant.
    assert_ne!(
        first_linear, first_trees,
        "each algorithm must be reported with the set it publishes, got {first_linear:?} for \
         both"
    );
    // And each is in the algorithm's OWN order: a read that sorted the set, or drew it from a
    // container that keeps it ordered by name, would answer the sorted sequence instead.
    for (case, sequence) in [
        ("the linear models algorithm", &first_linear),
        ("the gradient-boosted tree algorithm", &first_trees),
    ] {
        let mut sorted = sequence.clone();
        sorted.sort();
        assert_ne!(
            &sorted, sequence,
            "case {case:?}: the published set is reported in the algorithm's own order, which is \
             not the one a sort by Name answers with, got {sequence:?}"
        );
    }

    // Rows differ along what the rule generalises over: which algorithm the image names, which
    // published registry (and so which Region) publishes it, whether the path carries a tag, a
    // digest or neither, and what else the request states — none of which belongs to the
    // algorithm, so none of it may move an entry.
    let rows: Vec<(&str, &str, String, Value)> = vec![
        (
            "the same linear algorithm out of another Region's registry, with no tag",
            "linear",
            image_path("811284229777", "us-east-1", "linear-learner"),
            json!({}),
        ),
        (
            "the same linear algorithm pinned by digest, for a job whose hyperparameters carry \
             full precision",
            "linear",
            format!(
                "{}@sha256:{}",
                image_path("433757028032", "us-west-2", "linear-learner"),
                "4".repeat(64)
            ),
            json!({ "HyperParameters": { "l1": "0.000000123456789012345", "epochs": "15" } }),
        ),
        (
            "the same linear algorithm for a job that takes a second channel and asks for \
             time-series metrics",
            "linear",
            format!(
                "{}:1",
                image_path("811284229777", "us-east-1", "linear-learner")
            ),
            json!({
                "EnableSageMakerMetricsTimeSeries": true,
                "InputDataConfig": [
                    {
                        "ChannelName": "train",
                        "DataSource": {
                            "S3DataSource": {
                                "S3DataType": "S3Prefix",
                                "S3Uri": "s3://demo/train/",
                            },
                        },
                        "ContentType": "text/csv",
                    },
                    {
                        "ChannelName": "validation",
                        "DataSource": {
                            "S3DataSource": {
                                "S3DataType": "S3Prefix",
                                "S3Uri": "s3://demo/validation/",
                            },
                        },
                        "ContentType": "text/csv",
                    },
                ],
            }),
        ),
        (
            "the same tree algorithm out of another Region's registry, with no tag",
            "trees",
            image_path("811284229777", "us-east-1", "xgboost"),
            json!({}),
        ),
        (
            "the same tree algorithm pinned by digest, for a job on more compute",
            "trees",
            format!(
                "{}@sha256:{}",
                image_path("811284229777", "us-east-1", "xgboost"),
                "5".repeat(64)
            ),
            json!({
                "ResourceConfig": {
                    "InstanceType": "ml.m5.xlarge",
                    "InstanceCount": 2,
                    "VolumeSizeInGB": 20,
                },
            }),
        ),
    ];

    for (index, (case, algorithm, image, extra)) in rows.into_iter().enumerate() {
        let name = format!("positions-{index}");
        let reported = created_sequence(&emulator, case, &name, &image, &extra).await;
        let expected = match algorithm {
            "linear" => &first_linear,
            _ => &first_trees,
        };
        assert_same_positions(case, expected, &reported);
    }

    // And every read of ONE job answers the same sequence, so a client that resolved a metric by
    // index resolves the same metric whenever it reads — including after the store gained every
    // job above.
    for read in 1..=3 {
        let case = format!("read {read} of the first job, taken after the store changed");
        let described = emulator
            .ok(
                "DescribeTrainingJob",
                &json!({ "TrainingJobName": "positions-linear" }),
            )
            .await;
        assert_same_positions(&case, &first_linear, &metric_sequence(&case, &described));
    }
}
