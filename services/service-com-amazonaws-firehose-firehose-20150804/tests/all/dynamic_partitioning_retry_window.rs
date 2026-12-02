// SPDX-License-Identifier: CC0-1.0

//! The retry window a dynamic-partitioning configuration reports, over the real
//! `awsJson1_1` wire.
//!
//! "The retry behavior in case Firehose is unable to deliver data to an Amazon S3 prefix"
//! (`DynamicPartitioningConfiguration$RetryOptions`) is a window the destination retries
//! for whether or not the create named one, so a description reports it either way: the
//! value the configuration carries, else the window Firehose retries for by default — the
//! same rule every other retry window a description carries follows.

use serde_json::{json, Value};

use crate::delivery_stream_lifecycle::{at, Emulator, BUCKET_ARN, ROLE_ARN};

/// One row: the `RetryOptions` an extended Amazon S3 destination's dynamic partitioning is
/// created with, and the `DurationInSeconds` its description must report.
struct Case {
    case: &'static str,
    stream: &'static str,
    /// The `RetryOptions` the create carries, or `None` for a configuration that names none.
    configured: Option<Value>,
    reported: i64,
}

/// The window Firehose retries an undeliverable prefix for when the create named none.
const DEFAULT_DURATION_IN_SECONDS: i64 = 300;

/// The rows span what the rule generalises over: a configuration that names no window, one
/// that names a window of its own, and one at each published bound of the member
/// (`RetryOptions$DurationInSeconds` is ranged 0..7200 —
/// `smithy_query(query="shape", shape="RetryOptions")`).
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "no retry options at all",
            stream: "dp-retry-absent",
            configured: None,
            reported: DEFAULT_DURATION_IN_SECONDS,
        },
        Case {
            case: "an empty retry options block",
            stream: "dp-retry-empty",
            configured: Some(json!({})),
            reported: DEFAULT_DURATION_IN_SECONDS,
        },
        Case {
            case: "a window of its own",
            stream: "dp-retry-chosen",
            configured: Some(json!({ "DurationInSeconds": 120 })),
            reported: 120,
        },
        Case {
            case: "the lowest window the member admits",
            stream: "dp-retry-floor",
            configured: Some(json!({ "DurationInSeconds": 0 })),
            reported: 0,
        },
        Case {
            case: "the highest window the member admits",
            stream: "dp-retry-ceiling",
            configured: Some(json!({ "DurationInSeconds": 7200 })),
            reported: 7200,
        },
    ]
}

#[tokio::test]
async fn a_dynamic_partitioning_configuration_reports_the_window_it_retries_a_prefix_for() {
    let emulator = Emulator::new();
    let cases = cases();

    for case in &cases {
        let mut partitioning = json!({ "Enabled": true });
        if let Some(configured) = case.configured.clone() {
            partitioning["RetryOptions"] = configured;
        }
        let (status, created) = emulator
            .call(
                "CreateDeliveryStream",
                json!({
                    "DeliveryStreamName": case.stream,
                    "ExtendedS3DestinationConfiguration": {
                        "RoleARN": ROLE_ARN,
                        "BucketARN": BUCKET_ARN,
                        "Prefix": "raw/",
                        "DynamicPartitioningConfiguration": partitioning,
                    },
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {:?}: create got {status} with {created:?}",
            case.case
        );
    }

    for case in &cases {
        let (status, described) = emulator
            .call(
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": case.stream }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {:?}: describe got {status} with {described:?}",
            case.case
        );
        let partitioning = at(
            &described["DeliveryStreamDescription"]["Destinations"][0]
                ["ExtendedS3DestinationDescription"],
            "DynamicPartitioningConfiguration",
        )
        .clone();
        assert_eq!(
            at(&partitioning, "Enabled"),
            &json!(true),
            "case {:?}: expected the configuration to stay enabled, got {partitioning:?}",
            case.case
        );
        assert_eq!(
            at(&partitioning, "RetryOptions/DurationInSeconds").as_i64(),
            Some(case.reported),
            "case {:?}: expected DurationInSeconds {}, got {partitioning:?}",
            case.case,
            case.reported
        );
    }
}
