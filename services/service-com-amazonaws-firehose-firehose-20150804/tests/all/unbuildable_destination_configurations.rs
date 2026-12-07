// SPDX-License-Identifier: CC0-1.0

//! The cross-member rules a destination configuration has to satisfy before Firehose will
//! hold it, over the real `awsJson1_1` wire.
//!
//! The rule under test: Firehose decides whether it can BUILD the destination a request
//! describes before it writes anything — a combination of members it has no way to deliver
//! from is refused `InvalidArgumentException` (HTTP 400), so a create carrying one registers
//! no stream at all and an update carrying one leaves the destination it had. Two such
//! combinations are asserted here, each over the configuration that ends up IN FORCE (the
//! hints the request supplied, and the ones Firehose applies where it supplied none):
//!
//! * dynamic partitioning writes one object per partition key out of the buffer it
//!   assembles, so each buffering hint has a floor of its own above the member's modelled
//!   range (`BufferingHints$SizeInMBs` is modelled 1..128 and
//!   `BufferingHints$IntervalInSeconds` 0..900, so neither floor is a modelled constraint);
//! * converting the records to Parquet or ORC makes the delivered object the serializer's,
//!   so Firehose compresses nothing on top of it and a destination asking for both is
//!   refused.
//!
//! Each table row is one input the rule generalises over — the floors are asserted on each
//! published bound and one past it, and the compression rule on every value
//! `CompressionFormat` admits
//! (`crate::ops::types::shared_types::ADMITTED_COMPRESSION_FORMATS`) — and the recorded
//! cases are rows of them. The harness is the lifecycle suite's.

use serde_json::{json, Value};

use crate::delivery_stream_lifecycle::{
    at, error_code, error_message, s3_configuration, Emulator, BUCKET_ARN, ROLE_ARN,
};

/// The sentence Firehose states over a buffering hint below the floor dynamic partitioning
/// raises it to. The size floor's text is the one the recorded refusal carries.
fn below_the_floor(member: &str, floor: &str) -> String {
    format!("{member} must be at least {floor} when Dynamic Partitioning is enabled.")
}

/// The sentence Firehose states over a destination that converts its records AND asks for a
/// compressed object. The recorded refusal carries a further remediation clause that the
/// replay's own rendering budget cuts off, so what is asserted here is the part of it that is
/// observed.
const COMPRESSED_CONVERSION: &str =
    "The S3 destination's compression format must be set to UNCOMPRESSED when data format \
     conversion is enabled.";

/// The buffer size floor dynamic partitioning raises `SizeInMBs` to, and the largest size
/// the member's modelled range admits.
const SIZE_FLOOR: i64 = 64;
const SIZE_CEILING: i64 = 128;

/// The interval floor it raises `IntervalInSeconds` to, and the longest interval the
/// member's modelled range admits.
const INTERVAL_FLOOR: i64 = 60;
const INTERVAL_CEILING: i64 = 900;

/// An `ExtendedS3DestinationConfiguration` with the members a case varies.
///
/// `partitioning` is the `Enabled` of the `DynamicPartitioningConfiguration`, left out
/// altogether for `None`; `hints` the `BufferingHints` member, likewise.
fn extended_s3(hints: Option<Value>, partitioning: Option<bool>) -> Value {
    let mut config = json!({
        "RoleARN": ROLE_ARN,
        "BucketARN": BUCKET_ARN,
        "Prefix": "raw/",
    });
    if let Some(hints) = hints {
        config["BufferingHints"] = hints;
    }
    if let Some(enabled) = partitioning {
        config["DynamicPartitioningConfiguration"] = json!({ "Enabled": enabled });
    }
    config
}

/// A `DataFormatConversionConfiguration` that converts the records, with `enabled` as its
/// `Enabled` member (left out altogether for `None`).
fn conversion(enabled: Option<bool>) -> Value {
    let mut configuration = json!({
        "SchemaConfiguration": {
            "RoleARN": ROLE_ARN,
            "DatabaseName": "analytics",
            "TableName": "events",
            "Region": crate::delivery_stream_lifecycle::REGION,
            "VersionId": "LATEST",
        },
        "InputFormatConfiguration": { "Deserializer": { "OpenXJsonSerDe": {} } },
        "OutputFormatConfiguration": { "Serializer": { "ParquetSerDe": {} } },
    });
    if let Some(enabled) = enabled {
        configuration["Enabled"] = json!(enabled);
    }
    configuration
}

/// Create a stream whose sole destination is the extended Amazon S3 `config`, and answer
/// what the endpoint said.
async fn create(emulator: &Emulator, stream: &str, config: Value) -> (u16, Value) {
    emulator
        .call(
            "CreateDeliveryStream",
            json!({
                "DeliveryStreamName": stream,
                "DeliveryStreamType": "DirectPut",
                "ExtendedS3DestinationConfiguration": config,
            }),
        )
        .await
}

/// That the name `stream` is registered NOWHERE: the describe of it resolves no stream and
/// no listing carries it.
async fn registers_nothing(emulator: &Emulator, stream: &str, case: &str) {
    let (status, described) = emulator
        .call(
            "DescribeDeliveryStream",
            json!({ "DeliveryStreamName": stream }),
        )
        .await;
    assert_eq!(
        status, 400,
        "case {case:?}: the describe of the refused name must be refused, got {described:?}"
    );
    assert_eq!(
        error_code(&described),
        "ResourceNotFoundException",
        "case {case:?}: expected ResourceNotFoundException, got {described:?}"
    );

    let (status, listed) = emulator.call("ListDeliveryStreams", json!({})).await;
    assert_eq!(status, 200, "case {case:?}: the listing got {listed:?}");
    let names = listed["DeliveryStreamNames"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        !names.contains(&json!(stream)),
        "case {case:?}: {stream:?} must be in no listing, got {names:?}"
    );
}

/// One buffering case: the hints and the partitioning a create carries, and the refusal it
/// earns (`None` for a configuration Firehose builds).
struct BufferingCase {
    case: &'static str,
    hints: Option<Value>,
    partitioning: Option<bool>,
    refusal: Option<String>,
}

/// The rows: each buffering hint at the floor dynamic partitioning raises it to, one below
/// it, each published bound of the member's own range and one past it, and the same values
/// with partitioning absent or disabled — where the member's whole modelled range is
/// admitted.
fn buffering_cases() -> Vec<BufferingCase> {
    let size_member = "BufferingHints.SizeInMBs";
    let interval_member = "BufferingHints.IntervalInSeconds";
    vec![
        BufferingCase {
            case: "the smallest size the member admits, with no partitioning member",
            hints: Some(json!({ "SizeInMBs": 1, "IntervalInSeconds": 0 })),
            partitioning: None,
            refusal: None,
        },
        BufferingCase {
            case: "the same, with partitioning carried but disabled",
            hints: Some(json!({ "SizeInMBs": 1, "IntervalInSeconds": 0 })),
            partitioning: Some(false),
            refusal: None,
        },
        BufferingCase {
            case: "the smallest size the member admits, with partitioning enabled",
            hints: Some(json!({ "SizeInMBs": 1, "IntervalInSeconds": INTERVAL_FLOOR })),
            partitioning: Some(true),
            refusal: Some(below_the_floor(size_member, "64")),
        },
        BufferingCase {
            case: "one size below the partitioning floor",
            hints: Some(json!({
                "SizeInMBs": SIZE_FLOOR - 1,
                "IntervalInSeconds": INTERVAL_FLOOR,
            })),
            partitioning: Some(true),
            refusal: Some(below_the_floor(size_member, "64")),
        },
        BufferingCase {
            case: "the partitioning size floor itself",
            hints: Some(json!({
                "SizeInMBs": SIZE_FLOOR,
                "IntervalInSeconds": INTERVAL_FLOOR,
            })),
            partitioning: Some(true),
            refusal: None,
        },
        BufferingCase {
            case: "the largest size the member admits, with partitioning enabled",
            hints: Some(json!({
                "SizeInMBs": SIZE_CEILING,
                "IntervalInSeconds": INTERVAL_CEILING,
            })),
            partitioning: Some(true),
            refusal: None,
        },
        BufferingCase {
            case: "no buffering member at all, with partitioning enabled",
            hints: None,
            partitioning: Some(true),
            refusal: None,
        },
        BufferingCase {
            case: "a zero interval, which is an object written through, with partitioning",
            hints: Some(json!({ "SizeInMBs": SIZE_FLOOR, "IntervalInSeconds": 0 })),
            partitioning: Some(true),
            refusal: Some(below_the_floor(interval_member, "60 seconds")),
        },
        BufferingCase {
            case: "one second below the partitioning interval floor",
            hints: Some(json!({
                "SizeInMBs": SIZE_FLOOR,
                "IntervalInSeconds": INTERVAL_FLOOR - 1,
            })),
            partitioning: Some(true),
            refusal: Some(below_the_floor(interval_member, "60 seconds")),
        },
        BufferingCase {
            case: "the partitioning interval floor itself",
            hints: Some(json!({
                "SizeInMBs": SIZE_FLOOR,
                "IntervalInSeconds": INTERVAL_FLOOR,
            })),
            partitioning: Some(true),
            refusal: None,
        },
        BufferingCase {
            case: "both floors broken at once, which is stated over the size",
            hints: Some(json!({ "SizeInMBs": 5, "IntervalInSeconds": 0 })),
            partitioning: Some(true),
            refusal: Some(below_the_floor(size_member, "64")),
        },
    ]
}

#[tokio::test]
async fn dynamic_partitioning_raises_both_buffering_floors() {
    let emulator = Emulator::new();

    for (ordinal, row) in buffering_cases().into_iter().enumerate() {
        let stream = format!("partitioned-{ordinal}");
        let (status, answered) = create(
            &emulator,
            &stream,
            extended_s3(row.hints.clone(), row.partitioning),
        )
        .await;

        match row.refusal.as_deref() {
            Some(expected) => {
                assert_eq!(
                    status, 400,
                    "case {:?}: the create must be refused, got {answered:?}",
                    row.case
                );
                assert_eq!(
                    error_code(&answered),
                    "InvalidArgumentException",
                    "case {:?}: expected InvalidArgumentException, got {answered:?}",
                    row.case
                );
                assert_eq!(
                    error_message(&answered),
                    expected,
                    "case {:?}: expected {expected:?}, got {answered:?}",
                    row.case
                );
                registers_nothing(&emulator, &stream, row.case).await;
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {:?}: the create must be served, got {answered:?}",
                    row.case
                );
                // And the admitted configuration is the one a later read sees.
                emulator.await_active(&stream).await;
                let (status, described) = emulator
                    .call(
                        "DescribeDeliveryStream",
                        json!({ "DeliveryStreamName": &stream }),
                    )
                    .await;
                assert_eq!(
                    status, 200,
                    "case {:?}: the describe got {described:?}",
                    row.case
                );
                let reported = at(
                    &described,
                    "DeliveryStreamDescription/Destinations",
                )[0]["ExtendedS3DestinationDescription"]
                    .clone();
                if let Some(hints) = row.hints.as_ref() {
                    assert_eq!(
                        reported["BufferingHints"], *hints,
                        "case {:?}: the admitted hints are what a read sees, got {reported:?}",
                        row.case
                    );
                }
            }
        }
    }
}

/// One compression case: the conversion and the compression format a create carries, and
/// whether Firehose refuses the pair.
struct CompressionCase {
    case: &'static str,
    /// `None` carries no `DataFormatConversionConfiguration` at all; `Some(enabled)`
    /// carries one with that `Enabled` member (itself `None` for the member left out,
    /// which "Defaults to true").
    conversion: Option<Option<bool>>,
    compression: Option<&'static str>,
    refused: bool,
}

/// The rows: every value `CompressionFormat` admits
/// (`crate::ops::types::shared_types::ADMITTED_COMPRESSION_FORMATS` — the model's
/// `UNCOMPRESSED`, `GZIP`, `ZIP`, `Snappy`, `HADOOP_SNAPPY` plus the `ZSTD` this service
/// admits beyond the snapshot), each beside a conversion in force, and the same formats
/// with no conversion — where every one of them is admitted.
fn compression_cases() -> Vec<CompressionCase> {
    let mut rows = vec![
        CompressionCase {
            case: "neither a conversion nor a compression format",
            conversion: None,
            compression: None,
            refused: false,
        },
        CompressionCase {
            case: "a conversion naming no compression format",
            conversion: Some(None),
            compression: None,
            refused: false,
        },
        CompressionCase {
            case: "a conversion carried but disabled, beside a compressed object",
            conversion: Some(Some(false)),
            compression: Some("GZIP"),
            refused: false,
        },
        CompressionCase {
            case: "a conversion stated as enabled, beside a compressed object",
            conversion: Some(Some(true)),
            compression: Some("GZIP"),
            refused: true,
        },
    ];
    for format in service_com_amazonaws_firehose_firehose_20150804::ops::types::shared_types::ADMITTED_COMPRESSION_FORMATS
    {
        rows.push(CompressionCase {
            case: "a compression format with no conversion at all",
            conversion: None,
            compression: Some(format),
            refused: false,
        });
        rows.push(CompressionCase {
            case: "a compression format beside a conversion in force",
            conversion: Some(None),
            compression: Some(format),
            refused: *format != "UNCOMPRESSED",
        });
    }
    rows
}

#[tokio::test]
async fn a_converting_destination_delivers_an_uncompressed_object() {
    let emulator = Emulator::new();

    for (ordinal, row) in compression_cases().into_iter().enumerate() {
        let stream = format!("converted-{ordinal}");
        let mut config = extended_s3(
            Some(json!({ "SizeInMBs": SIZE_FLOOR, "IntervalInSeconds": INTERVAL_FLOOR })),
            None,
        );
        if let Some(enabled) = row.conversion {
            config["DataFormatConversionConfiguration"] = conversion(enabled);
        }
        if let Some(compression) = row.compression {
            config["CompressionFormat"] = json!(compression);
        }
        let named = format!("{:?} ({:?})", row.case, row.compression);
        let (status, answered) = create(&emulator, &stream, config).await;

        if row.refused {
            assert_eq!(
                status, 400,
                "case {named}: the create must be refused, got {answered:?}"
            );
            assert_eq!(
                error_code(&answered),
                "InvalidArgumentException",
                "case {named}: expected InvalidArgumentException, got {answered:?}"
            );
            assert_eq!(
                error_message(&answered),
                COMPRESSED_CONVERSION,
                "case {named}: expected {COMPRESSED_CONVERSION:?}, got {answered:?}"
            );
            registers_nothing(&emulator, &stream, &named).await;
        } else {
            assert_eq!(
                status, 200,
                "case {named}: the create must be served, got {answered:?}"
            );
            emulator.await_active(&stream).await;
            let (status, described) = emulator
                .call(
                    "DescribeDeliveryStream",
                    json!({ "DeliveryStreamName": &stream }),
                )
                .await;
            assert_eq!(status, 200, "case {named}: the describe got {described:?}");
            let reported = at(&described, "DeliveryStreamDescription/Destinations")[0]
                ["ExtendedS3DestinationDescription"]
                .clone();
            if let Some(compression) = row.compression {
                assert_eq!(
                    reported["CompressionFormat"],
                    json!(compression),
                    "case {named}: the admitted format is what a read sees, got {reported:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn an_update_answers_the_same_destination_rules_over_the_merged_configuration() {
    let emulator = Emulator::new();

    // A destination that partitions dynamically out of a buffer at the floor.
    let (status, created) = create(
        &emulator,
        "merged-rules",
        extended_s3(
            Some(json!({ "SizeInMBs": SIZE_FLOOR, "IntervalInSeconds": INTERVAL_FLOOR })),
            Some(true),
        ),
    )
    .await;
    assert_eq!(status, 200, "the create got {created:?}");
    emulator.await_active("merged-rules").await;

    // (case, the update's buffering hints, the refusal the merged configuration earns)
    let rows: Vec<(&str, Value, Option<String>)> = vec![
        (
            "an update that shrinks the buffer below the partitioning floor",
            json!({ "SizeInMBs": 8, "IntervalInSeconds": INTERVAL_FLOOR }),
            Some(below_the_floor("BufferingHints.SizeInMBs", "64")),
        ),
        (
            "an update that shortens the interval to zero",
            json!({ "SizeInMBs": SIZE_FLOOR, "IntervalInSeconds": 0 }),
            Some(below_the_floor(
                "BufferingHints.IntervalInSeconds",
                "60 seconds",
            )),
        ),
        (
            "an update that grows the buffer, which the merged rules admit",
            json!({ "SizeInMBs": SIZE_CEILING, "IntervalInSeconds": INTERVAL_CEILING }),
            None,
        ),
    ];

    for (case, hints, refusal) in rows {
        let before = describe(&emulator, "merged-rules").await;
        let version = before["VersionId"].as_str().unwrap_or_default().to_string();
        let destination_id = before["Destinations"][0]["DestinationId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let (status, answered) = emulator
            .call(
                "UpdateDestination",
                json!({
                    "DeliveryStreamName": "merged-rules",
                    "CurrentDeliveryStreamVersionId": &version,
                    "DestinationId": &destination_id,
                    "ExtendedS3DestinationUpdate": { "BufferingHints": hints.clone() },
                }),
            )
            .await;
        match refusal.as_deref() {
            Some(expected) => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: the update must be refused, got {answered:?}"
                );
                assert_eq!(
                    error_code(&answered),
                    "InvalidArgumentException",
                    "case {case:?}: expected InvalidArgumentException, got {answered:?}"
                );
                assert_eq!(
                    error_message(&answered),
                    expected,
                    "case {case:?}: expected {expected:?}, got {answered:?}"
                );
                // A refused update writes nothing: the version and the hints in force are
                // the ones a read saw before it.
                let after = describe(&emulator, "merged-rules").await;
                assert_eq!(
                    after["VersionId"], before["VersionId"],
                    "case {case:?}: the version must be untouched, got {after:?}"
                );
                assert_eq!(
                    after["Destinations"][0], before["Destinations"][0],
                    "case {case:?}: the destination must be untouched, got {after:?}"
                );
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: the update must be applied, got {answered:?}"
                );
                let after = describe(&emulator, "merged-rules").await;
                assert_eq!(
                    at(
                        &after["Destinations"][0],
                        "ExtendedS3DestinationDescription/BufferingHints"
                    ),
                    &hints,
                    "case {case:?}: the applied hints are what a read sees, got {after:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_destination_update_that_merges_nothing_is_no_conflicting_merge() {
    let emulator = Emulator::new();
    let (status, created) = emulator
        .call(
            "CreateDeliveryStream",
            json!({
                "DeliveryStreamName": "repeated-update",
                "DeliveryStreamType": "DirectPut",
                "S3DestinationConfiguration": s3_configuration(),
            }),
        )
        .await;
    assert_eq!(status, 200, "the create got {created:?}");
    emulator.await_active("repeated-update").await;

    let first = describe(&emulator, "repeated-update").await;
    let destination_id = first["Destinations"][0]["DestinationId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let version = first["VersionId"].as_str().unwrap_or_default().to_string();

    // The update the caller makes: applied, and the version moves on.
    let request = json!({
        "DeliveryStreamName": "repeated-update",
        "CurrentDeliveryStreamVersionId": &version,
        "DestinationId": &destination_id,
        "S3DestinationUpdate": { "Prefix": "corrected/" },
    });
    let (status, applied) = emulator.call("UpdateDestination", request.clone()).await;
    assert_eq!(status, 200, "the first update got {applied:?}");
    let settled = describe(&emulator, "repeated-update").await;
    assert_ne!(
        settled["VersionId"], first["VersionId"],
        "the applied update moves the version on, got {settled:?}"
    );

    // The SAME request again, still conditional on the version the caller read: its merge
    // leaves the destination exactly as it already is, so it conflicts with nothing and is
    // answered the empty output rather than a conflict — and it moves nothing.
    for attempt in 1..=2 {
        let (status, repeated) = emulator.call("UpdateDestination", request.clone()).await;
        assert_eq!(
            status, 200,
            "attempt {attempt}: a repeated update must be served, got {repeated:?}"
        );
        let after = describe(&emulator, "repeated-update").await;
        assert_eq!(
            after["VersionId"], settled["VersionId"],
            "attempt {attempt}: a repeated update mints no version, got {after:?}"
        );
        assert_eq!(
            after["Destinations"][0], settled["Destinations"][0],
            "attempt {attempt}: a repeated update changes nothing, got {after:?}"
        );
    }

    // An update at the same stale version that WOULD change the destination is the
    // conflicting merge the guard is for.
    let mut conflicting = request.clone();
    conflicting["S3DestinationUpdate"] = json!({ "Prefix": "elsewhere/" });
    let (status, refused) = emulator.call("UpdateDestination", conflicting).await;
    assert_eq!(status, 400, "the conflicting update got {refused:?}");
    assert_eq!(
        error_code(&refused),
        "ConcurrentModificationException",
        "a stale update that changes the destination conflicts, got {refused:?}"
    );
    let after = describe(&emulator, "repeated-update").await;
    assert_eq!(
        after["Destinations"][0], settled["Destinations"][0],
        "the refused update writes nothing, got {after:?}"
    );
}

/// The `DeliveryStreamDescription` of `stream`.
async fn describe(emulator: &Emulator, stream: &str) -> Value {
    let (status, described) = emulator
        .call(
            "DescribeDeliveryStream",
            json!({ "DeliveryStreamName": stream }),
        )
        .await;
    assert_eq!(status, 200, "describe {stream}: got {described:?}");
    described["DeliveryStreamDescription"].clone()
}
