// SPDX-License-Identifier: CC0-1.0

//! The buffering and dynamic-partitioning members an EXTENDED Amazon S3 destination
//! description reports when the create named none.
//!
//! The rule under test: `DescribeDeliveryStream` reports the buffering an extended Amazon
//! S3 destination is actually in force with, so a create that named no `SizeInMBs` reads
//! back the size Firehose applies for that destination — the documented 5 MiB where its
//! records are written through as they arrive, and the largest size the member admits (128,
//! the maximum of `SizeInMBs`' modelled range) where a delivered object is assembled from
//! the whole buffer, which is what an in-force `DataFormatConversionConfiguration` or an
//! enabled `DynamicPartitioningConfiguration` asks for — on BOTH the
//! `ExtendedS3DestinationDescription` and the deprecated `S3DestinationDescription` mirror
//! of the same destination. By the same rule, a destination that configured dynamic
//! partitioning reports its `RetryOptions` with the retry window in force, because "the
//! retry behavior in case Firehose is unable to deliver data to an Amazon S3 prefix"
//! applies whether or not the create spelled it out.
//!
//! The rows differ along what the rule generalises over: WHICH mechanism the destination
//! configures (neither, dynamic partitioning, format conversion, both), whether that
//! mechanism is in force or switched off with its configuration preserved
//! (`DataFormatConversionConfiguration$Enabled` "Defaults to `true`"), which serializer the
//! conversion writes (Parquet, ORC), whether the create supplied buffering or retry values,
//! and — where it did — those values at the published bounds of their ranges (`SizeInMBs`
//! 1..128, `IntervalInSeconds` 0..900, `DurationInSeconds` 0..7200, from
//! `smithy_query(query="shape",shape="BufferingHints,RetryOptions,
//! DynamicPartitioningConfiguration,DataFormatConversionConfiguration")`).
//!
//! Every request goes through the real router, so what is asserted is the wire body a
//! client sees. The harness (`Emulator`, the ARNs, `at`) is the lifecycle suite's.

use serde_json::{json, Value};

use crate::delivery_stream_lifecycle::{at, Emulator, BUCKET_ARN, REGION, ROLE_ARN};

/// The processing configuration dynamic partitioning derives its partition keys through:
/// the keys come from the `MetadataExtractionQuery` of an enabled `MetadataExtraction`
/// processor, so a destination that partitions carries one.
fn metadata_extraction() -> Value {
    json!({
        "Enabled": true,
        "Processors": [{
            "Type": "MetadataExtraction",
            "Parameters": [
                { "ParameterName": "MetadataExtractionQuery", "ParameterValue": "{dept:.dept}" },
                { "ParameterName": "JsonParsingEngine", "ParameterValue": "JQ-1.6" },
            ],
        }],
    })
}

/// A `DataFormatConversionConfiguration` writing `serializer`, with the Glue table the
/// column information would come from.
fn conversion(serializer: Value, enabled: Option<bool>) -> Value {
    let mut config = json!({
        "SchemaConfiguration": {
            "RoleARN": ROLE_ARN,
            "DatabaseName": "analytics",
            "TableName": "events",
            "Region": REGION,
        },
        "InputFormatConfiguration": {
            "Deserializer": { "OpenXJsonSerDe": {} },
        },
        "OutputFormatConfiguration": { "Serializer": serializer },
    });
    if let Some(enabled) = enabled {
        config["Enabled"] = json!(enabled);
    }
    config
}

/// One create, and what the description it reads back as must report.
struct Case {
    case: &'static str,
    stream: &'static str,
    config: Value,
    /// `(path inside `ExtendedS3DestinationDescription`, the value it must report)`. A
    /// `Value::Null` expectation means the member must be ABSENT.
    expected: Vec<(&'static str, Value)>,
}

fn cases() -> Vec<Case> {
    vec![
        // A destination that assembles nothing: its records are written through, so the
        // plain documented buffer size stands and there is no partitioning to report.
        Case {
            case: "an extended destination with neither mechanism and no buffering member",
            stream: "extended-plain-defaults",
            config: json!({ "RoleARN": ROLE_ARN, "BucketARN": BUCKET_ARN }),
            expected: vec![
                ("BufferingHints/SizeInMBs", json!(5)),
                ("BufferingHints/IntervalInSeconds", json!(300)),
                ("DynamicPartitioningConfiguration", Value::Null),
            ],
        },
        // A supplied value is reported as given whatever Firehose would have applied: the
        // smallest buffer and the shortest interval the members admit.
        Case {
            case: "an extended destination with neither mechanism that supplied buffering \
                   at its smallest published values",
            stream: "extended-plain-supplied",
            config: json!({
                "RoleARN": ROLE_ARN,
                "BucketARN": BUCKET_ARN,
                "BufferingHints": { "SizeInMBs": 1, "IntervalInSeconds": 0 },
            }),
            expected: vec![
                ("BufferingHints/SizeInMBs", json!(1)),
                ("BufferingHints/IntervalInSeconds", json!(0)),
                ("DynamicPartitioningConfiguration", Value::Null),
            ],
        },
        Case {
            case: "dynamic partitioning enabled with no buffering and no retry member",
            stream: "extended-partitioned-defaults",
            config: json!({
                "RoleARN": ROLE_ARN,
                "BucketARN": BUCKET_ARN,
                "DynamicPartitioningConfiguration": { "Enabled": true },
                "ProcessingConfiguration": metadata_extraction(),
            }),
            expected: vec![
                ("BufferingHints/SizeInMBs", json!(128)),
                ("BufferingHints/IntervalInSeconds", json!(300)),
                ("DynamicPartitioningConfiguration/Enabled", json!(true)),
                (
                    "DynamicPartitioningConfiguration/RetryOptions/DurationInSeconds",
                    json!(300),
                ),
            ],
        },
        // A supplied size is the size, whatever Firehose would have applied: here the
        // smallest values dynamic partitioning admits (it floors a partitioned
        // destination's `SizeInMBs` at 64 and its `IntervalInSeconds` at 60 seconds, above
        // the modelled range of either member).
        Case {
            case: "dynamic partitioning enabled with buffering supplied at the smallest \
                   values it admits",
            stream: "extended-partitioned-supplied",
            config: json!({
                "RoleARN": ROLE_ARN,
                "BucketARN": BUCKET_ARN,
                "BufferingHints": { "SizeInMBs": 64, "IntervalInSeconds": 60 },
                "DynamicPartitioningConfiguration": { "Enabled": true },
                "ProcessingConfiguration": metadata_extraction(),
            }),
            expected: vec![
                ("BufferingHints/SizeInMBs", json!(64)),
                ("BufferingHints/IntervalInSeconds", json!(60)),
                (
                    "DynamicPartitioningConfiguration/RetryOptions/DurationInSeconds",
                    json!(300),
                ),
            ],
        },
        // A retry window of zero is a value, not an absence: it must not be read as
        // "nothing supplied" and replaced by the window Firehose would have applied.
        Case {
            case: "dynamic partitioning that asked for no retries at all",
            stream: "extended-partitioned-no-retries",
            config: json!({
                "RoleARN": ROLE_ARN,
                "BucketARN": BUCKET_ARN,
                "DynamicPartitioningConfiguration": {
                    "Enabled": true,
                    "RetryOptions": { "DurationInSeconds": 0 },
                },
                "ProcessingConfiguration": metadata_extraction(),
            }),
            expected: vec![
                ("BufferingHints/SizeInMBs", json!(128)),
                (
                    "DynamicPartitioningConfiguration/RetryOptions/DurationInSeconds",
                    json!(0),
                ),
            ],
        },
        Case {
            case: "dynamic partitioning retrying for the longest window its range admits",
            stream: "extended-partitioned-longest-retry",
            config: json!({
                "RoleARN": ROLE_ARN,
                "BucketARN": BUCKET_ARN,
                "BufferingHints": { "SizeInMBs": 128, "IntervalInSeconds": 900 },
                "DynamicPartitioningConfiguration": {
                    "Enabled": true,
                    "RetryOptions": { "DurationInSeconds": 7200 },
                },
                "ProcessingConfiguration": metadata_extraction(),
            }),
            expected: vec![
                ("BufferingHints/SizeInMBs", json!(128)),
                ("BufferingHints/IntervalInSeconds", json!(900)),
                (
                    "DynamicPartitioningConfiguration/RetryOptions/DurationInSeconds",
                    json!(7200),
                ),
            ],
        },
        // Partitioning switched off assembles nothing, so the plain default stands — and
        // the configuration the destination still carries is reported with its retry
        // window, which is what "preserving the configuration details" means.
        Case {
            case: "a dynamic-partitioning configuration present but disabled",
            stream: "extended-partitioning-off",
            config: json!({
                "RoleARN": ROLE_ARN,
                "BucketARN": BUCKET_ARN,
                "DynamicPartitioningConfiguration": { "Enabled": false },
            }),
            expected: vec![
                ("BufferingHints/SizeInMBs", json!(5)),
                ("BufferingHints/IntervalInSeconds", json!(300)),
                ("DynamicPartitioningConfiguration/Enabled", json!(false)),
                (
                    "DynamicPartitioningConfiguration/RetryOptions/DurationInSeconds",
                    json!(300),
                ),
            ],
        },
        Case {
            case: "format conversion to Parquet in force with no buffering member",
            stream: "extended-parquet-defaults",
            config: json!({
                "RoleARN": ROLE_ARN,
                "BucketARN": BUCKET_ARN,
                "DataFormatConversionConfiguration":
                    conversion(json!({ "ParquetSerDe": {} }), Some(true)),
            }),
            expected: vec![
                ("BufferingHints/SizeInMBs", json!(128)),
                ("BufferingHints/IntervalInSeconds", json!(300)),
                ("DataFormatConversionConfiguration/Enabled", json!(true)),
                ("DynamicPartitioningConfiguration", Value::Null),
            ],
        },
        // "Defaults to true": a conversion configuration that does not spell `Enabled` out
        // converts, so the buffer it assembles a file from is the larger one.
        Case {
            case: "format conversion to ORC that left Enabled unstated",
            stream: "extended-orc-default-enabled",
            config: json!({
                "RoleARN": ROLE_ARN,
                "BucketARN": BUCKET_ARN,
                "DataFormatConversionConfiguration":
                    conversion(json!({ "OrcSerDe": {} }), None),
            }),
            expected: vec![
                ("BufferingHints/SizeInMBs", json!(128)),
                ("BufferingHints/IntervalInSeconds", json!(300)),
            ],
        },
        Case {
            case: "format conversion switched off with its configuration preserved",
            stream: "extended-conversion-off",
            config: json!({
                "RoleARN": ROLE_ARN,
                "BucketARN": BUCKET_ARN,
                "DataFormatConversionConfiguration":
                    conversion(json!({ "ParquetSerDe": {} }), Some(false)),
            }),
            expected: vec![
                ("BufferingHints/SizeInMBs", json!(5)),
                ("BufferingHints/IntervalInSeconds", json!(300)),
                ("DataFormatConversionConfiguration/Enabled", json!(false)),
            ],
        },
        Case {
            case: "format conversion in force under a supplied size inside the range",
            stream: "extended-parquet-supplied",
            config: json!({
                "RoleARN": ROLE_ARN,
                "BucketARN": BUCKET_ARN,
                "BufferingHints": { "SizeInMBs": 64, "IntervalInSeconds": 120 },
                "DataFormatConversionConfiguration":
                    conversion(json!({ "ParquetSerDe": {} }), Some(true)),
            }),
            expected: vec![
                ("BufferingHints/SizeInMBs", json!(64)),
                ("BufferingHints/IntervalInSeconds", json!(120)),
            ],
        },
        Case {
            case: "both mechanisms in force with no buffering member",
            stream: "extended-parquet-partitioned",
            config: json!({
                "RoleARN": ROLE_ARN,
                "BucketARN": BUCKET_ARN,
                // A partition-key prefix, with the error output prefix that reports the
                // records whose key could not be derived.
                "Prefix": "events/!{partitionKeyFromQuery:dept}/",
                "ErrorOutputPrefix": "errors/!{firehose:error-output-type}/",
                "DynamicPartitioningConfiguration": { "Enabled": true },
                "ProcessingConfiguration": metadata_extraction(),
                "DataFormatConversionConfiguration":
                    conversion(json!({ "ParquetSerDe": {} }), Some(true)),
            }),
            expected: vec![
                ("BufferingHints/SizeInMBs", json!(128)),
                ("BufferingHints/IntervalInSeconds", json!(300)),
                (
                    "DynamicPartitioningConfiguration/RetryOptions/DurationInSeconds",
                    json!(300),
                ),
            ],
        },
    ]
}

#[tokio::test]
async fn an_extended_s3_description_reports_the_buffering_and_retry_it_is_in_force_with() {
    let emulator = Emulator::new();

    for case in cases() {
        let (status, created) = emulator
            .call(
                "CreateDeliveryStream",
                json!({
                    "DeliveryStreamName": case.stream,
                    "DeliveryStreamType": "DirectPut",
                    "ExtendedS3DestinationConfiguration": case.config.clone(),
                }),
            )
            .await;
        assert_eq!(status, 200, "case {:?}: create got {created:?}", case.case);

        let (status, described) = emulator
            .call(
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": case.stream }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {:?}: describe got {described:?}",
            case.case
        );
        // A Firehose stream has one destination, so the description under test is the
        // first.
        let destination = described["DeliveryStreamDescription"]["Destinations"][0].clone();
        let extended = destination["ExtendedS3DestinationDescription"].clone();
        for (path, expected) in &case.expected {
            let actual = at(&extended, path);
            assert_eq!(
                actual, expected,
                "case {:?}: expected {path} to be {expected:?}, got {actual:?} in \
                 {extended:?}",
                case.case
            );
        }

        // The deprecated mirror of the same destination reports the same effective
        // buffering: a client reading either member sees one buffer size.
        let mirrored = destination["S3DestinationDescription"]["BufferingHints"].clone();
        assert_eq!(
            mirrored, extended["BufferingHints"],
            "case {:?}: the mirror must report the same buffering, got {mirrored:?} in \
             {destination:?}",
            case.case
        );
    }
}
