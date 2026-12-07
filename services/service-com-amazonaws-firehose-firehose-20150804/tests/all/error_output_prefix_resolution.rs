// SPDX-License-Identifier: CC0-1.0

//! What an `ErrorOutputPrefix` may be built from, and what it then delivers.
//!
//! The rule under test: a record is written under the destination's `ErrorOutputPrefix` ("A
//! prefix that Firehose evaluates and adds to failed records before writing them to S3" —
//! `ErrorOutputPrefix`) precisely BECAUSE its own partition keys could not be placed, so that
//! prefix can never be built from one of them: a configuration naming a dynamic-partitioning
//! namespace there is refused when it is submitted, and one built from the expressions the
//! error output CAN evaluate writes its object on the first attempt, rather than the
//! destination being left owing a delivery it could never make.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::delivery_stream_lifecycle::ROLE_ARN;
use crate::destination_delivery::{partitioned_buffering, Emulator};

/// How long the error output is waited for before a case fails.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(10);

/// How often the destination is polled while waiting.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The refusal a configuration building an error output prefix from a partition key earns.
const PARTITION_KEY_REFUSED: &str =
    "Dynamic Partitioning Namespaces can't be part of an error prefix expression";

/// One error-output case: the configured `ErrorOutputPrefix` and what it must expand to.
struct ErrorPrefixRow {
    case: &'static str,
    /// The prefix as configured, `{leg}` standing for the case's own first segment.
    configured: &'static str,
    /// What that prefix expands to, `{leg}` likewise.
    expanded: &'static str,
}

/// The error-output cases Firehose serves.
///
/// Every row carries the one expression an error output prefix beside a `Prefix` with
/// expressions has to carry (`!{firehose:error-output-type}`), and the rows differ along what
/// the rule generalises over: where in the prefix that expression sits, and whether the prefix
/// also carries a `!{timestamp:...}` expansion, one of its own and several at different
/// resolutions.
fn error_prefix_rows() -> Vec<ErrorPrefixRow> {
    vec![
        ErrorPrefixRow {
            case: "the error output type as the whole second segment",
            configured: "{leg}!{firehose:error-output-type}/",
            expanded: "{leg}metadata-extraction-failed/",
        },
        ErrorPrefixRow {
            case: "the error output type inside a segment of literal text",
            configured: "{leg}why=!{firehose:error-output-type}-x/",
            expanded: "{leg}why=metadata-extraction-failed-x/",
        },
        ErrorPrefixRow {
            case: "a timestamp expansion before the error output type",
            configured: "{leg}y=!{timestamp:yyyy}/!{firehose:error-output-type}/",
            expanded: "{leg}y=",
        },
        ErrorPrefixRow {
            case: "several timestamp expansions after the error output type",
            configured: "{leg}!{firehose:error-output-type}/d=!{timestamp:yyyy-MM-dd}/\
                         h=!{timestamp:HH}/",
            expanded: "{leg}metadata-extraction-failed/d=",
        },
    ]
}

#[tokio::test]
async fn an_error_output_prefix_the_service_can_evaluate_writes_the_error_output() {
    let emulator = Emulator::new();
    let bucket = "error-output-prefix-bucket";
    emulator.create_bucket(bucket).await;

    let rows = error_prefix_rows();
    let mut legs: Vec<(String, String, &'static str)> = Vec::new();
    for (ordinal, row) in rows.iter().enumerate() {
        let stream = format!("err-prefix-{ordinal}");
        let leg = format!("{stream}-err/");
        emulator
            .firehose_ok(
                "CreateDeliveryStream",
                json!({
                    "DeliveryStreamName": stream,
                    "DeliveryStreamType": "DirectPut",
                    "ExtendedS3DestinationConfiguration":
                        destination(bucket, &stream, &row.configured.replace("{leg}", &leg)),
                }),
            )
            .await;
        legs.push((stream, leg, row.case));
    }
    // Each stream is awaited for the ACTIVE status the clock owes it — the condition a put
    // needs — rather than for a span of time.
    for (stream, _, _) in &legs {
        emulator.await_active(stream).await;
    }

    for (stream, _, case) in &legs {
        let (status, answered) = emulator.put_record(stream, b"{\"dept\":\"sales\"}").await;
        assert_eq!(
            status, 200,
            "case {case:?}: the put must be accepted, got {answered:?}"
        );
    }
    // Every destination here partitions dynamically, so each asks for the buffering interval
    // that requires; the case drives those buffers' clock rather than waiting the minute out.
    emulator.bring_partitioned_buffers_due();

    for ((_, leg, case), row) in legs.iter().zip(&rows) {
        let expected = row.expanded.replace("{leg}", leg);
        let deadline = Instant::now() + DELIVERY_DEADLINE;
        let key = loop {
            let keys = emulator.keys_under(bucket, leg).await;
            if let Some(key) = keys.into_iter().next() {
                break key;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the error output must be written under {leg:?}, and the \
                 destination must not be left owing a delivery it can never make"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        };
        assert!(
            key.starts_with(&expected),
            "case {case:?}: expected the error output under {expected:?}, got {key:?}"
        );
    }
}

/// One refused case: the `ErrorOutputPrefix` that names a partition key.
struct RefusedRow {
    case: &'static str,
    error_output_prefix: &'static str,
}

/// The refused cases.
///
/// The rows differ along what the rule generalises over: which of the two
/// dynamic-partitioning namespaces the prefix names (the one a metadata-extraction query
/// derives and the one a data transformation returns), where in the prefix it sits, whether
/// the prefix also carries the expressions the error output does evaluate, and whether it
/// names both namespaces at once.
fn refused_rows() -> Vec<RefusedRow> {
    vec![
        RefusedRow {
            case: "a partition key from the query, after the error output type",
            error_output_prefix: "e/!{firehose:error-output-type}/!{partitionKeyFromQuery:dept}/",
        },
        RefusedRow {
            case: "a partition key from a data transformation, as the whole second segment",
            error_output_prefix: "e/!{partitionKeyFromLambda:dept}/",
        },
        RefusedRow {
            case: "both partition-key namespaces beside a timestamp that is evaluated",
            error_output_prefix: "e/!{partitionKeyFromQuery:dept}/!{partitionKeyFromLambda:team}/\
                                  y=!{timestamp:yyyy}/",
        },
        RefusedRow {
            case: "a partition key inside a segment of literal text",
            error_output_prefix: "e/dept=!{partitionKeyFromQuery:dept}/\
                                  !{firehose:error-output-type}/",
        },
    ]
}

#[tokio::test]
async fn an_error_output_prefix_built_from_a_partition_key_is_refused() {
    let emulator = Emulator::new();
    let bucket = "error-output-prefix-refusal-bucket";
    emulator.create_bucket(bucket).await;

    for (ordinal, row) in refused_rows().into_iter().enumerate() {
        let stream = format!("err-prefix-refused-{ordinal}");
        let (status, answered) = emulator
            .firehose(
                "CreateDeliveryStream",
                json!({
                    "DeliveryStreamName": stream,
                    "DeliveryStreamType": "DirectPut",
                    "ExtendedS3DestinationConfiguration":
                        destination(bucket, &stream, row.error_output_prefix),
                }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {:?}: the create must be refused, got {answered:?}",
            row.case
        );
        assert_eq!(
            answered["__type"].as_str(),
            Some("InvalidArgumentException"),
            "case {:?}: expected InvalidArgumentException, got {answered:?}",
            row.case
        );
        assert_eq!(
            answered["message"].as_str(),
            Some(PARTITION_KEY_REFUSED),
            "case {:?}: expected {PARTITION_KEY_REFUSED:?}, got {answered:?}",
            row.case
        );

        // And the refused name is registered nowhere: the lookup that follows resolves no
        // stream.
        let (status, described) = emulator
            .firehose(
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": stream }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {:?}: the refused name must resolve no stream, got {described:?}",
            row.case
        );
        assert_eq!(
            described["__type"].as_str(),
            Some("ResourceNotFoundException"),
            "case {:?}: expected ResourceNotFoundException, got {described:?}",
            row.case
        );
    }
}

/// The destination every case configures: a `Prefix` whose partition key only a data
/// transformation could supply — and this emulator runs none, so every record goes to the
/// error output — beside the `ErrorOutputPrefix` the case is about.
fn destination(bucket: &str, stream: &str, error_output_prefix: &str) -> serde_json::Value {
    json!({
        "RoleARN": ROLE_ARN,
        "BucketARN": format!("arn:aws:s3:::{bucket}"),
        "Prefix": format!("{stream}/!{{partitionKeyFromLambda:dept}}/"),
        "ErrorOutputPrefix": error_output_prefix,
        "BufferingHints": partitioned_buffering(),
        "CompressionFormat": "UNCOMPRESSED",
        "DynamicPartitioningConfiguration": { "Enabled": true },
        "ProcessingConfiguration": {
            "Enabled": true,
            "Processors": [{
                "Type": "MetadataExtraction",
                "Parameters": [
                    { "ParameterName": "MetadataExtractionQuery", "ParameterValue": "{dept:.dept}" },
                    { "ParameterName": "JsonParsingEngine", "ParameterValue": "JQ-1.6" },
                ],
            }],
        },
    })
}
