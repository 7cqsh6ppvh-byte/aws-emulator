// SPDX-License-Identifier: CC0-1.0

//! The compression formats a destination of this service may ask for: the catalogue this
//! service's own model declares, which is the published snapshot's plus the one value the
//! overlay beside it adds (`smithy-model/local-additions.json`, see
//! `smithy-model/LOCAL-ADDITIONS.md`).
//!
//! The rule asserted here: the values an enumerated member admits, and the values a refusal
//! of a value outside it enumerates, are the values the service's own model declares for
//! that type — so every value of the catalogue is a compression format a destination
//! configures, reports back and delivers its objects encoded with, at every member that
//! carries one, and a value outside the catalogue is refused `ValidationException` with the
//! whole set stated.
//!
//! The rows span what the rule generalises over on both halves:
//!
//! * the model: WHICH shape the overlay restates (the four structures whose
//!   `CompressionFormat` member a request carries, the strings and the other enum those
//!   structures' members target, and the structures they target) and WHAT it restates of
//!   each (member targets and traits, a length bound, a pattern, enum values);
//! * the wire: WHICH value is configured (every value the catalogue holds), WHICH member
//!   carries it (a create's extended and deprecated destination, a backup configuration, a
//!   nested Amazon S3 configuration under another destination, and both of the updates),
//!   and HOW a value outside the catalogue is spelled (a format the service does not take,
//!   an admitted value miscased, one with a trailing space, a value of another type, the
//!   empty string).
//!
//! The one thing the model halves cannot compare is what codegen does not read: the overlay
//! restates what the generated types are built from — targets, enum values and the
//! `smithy.api` traits the validating walk enforces — so prose documentation is dropped from
//! both sides before they are compared, and a structure a member targets is restated by its
//! TYPE alone, because such a member is validated and serialized through the nested Rust
//! type's own schema, which is still generated from the snapshot.
//!
//! When a refreshed snapshot declares the local value itself, this suite fails and the local
//! declaration should give way to the modelled shape — which is the point: the overlay
//! exists only for what the snapshot does not carry.

use std::io::Read;

use serde_json::{json, Map, Value};

use service_com_amazonaws_firehose_firehose_20150804::ops::types::shared_types::{
    ADMITTED_COMPRESSION_FORMATS, COMPRESSION_FORMAT_VALUES,
};

use crate::delivery_stream_lifecycle::{
    at, error_code, error_message, Emulator, BUCKET_ARN, ROLE_ARN,
};

/// The published model snapshot this crate is generated from, embedded at compile time so
/// the local declaration is checked against the model rather than against a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-firehose-firehose-20150804.json"
));

/// The overlay model the local declarations are generated from, embedded for the same
/// reason: what it restates of the snapshot must still match it.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// The enumerated type the overlay declares a value of its own for, and that value.
const LOCAL_VALUE: (&str, &str) = ("com.amazonaws.firehose#CompressionFormat", "ZSTD");

/// The code a request refused at the model's boundary carries.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The listing a refusal states `CompressionFormat`'s value set in, which is the order the
/// service's own table is walked in (`src/service/enum_value_sets.rs`).
///
/// `pub(crate)` so a sibling suite expecting that clause words it the same way rather than
/// carrying a second copy of the listing.
pub(crate) const STATED_LISTING: &str = "ZIP, ZSTD, HADOOP_SNAPPY, Snappy, GZIP, UNCOMPRESSED";

// =============================================================================
// 1. The overlay restates the snapshot exactly, but for the value it adds
// =============================================================================

/// How much of a snapshot declaration the overlay restates, which is how much of it codegen
/// reads.
#[derive(Debug, Clone, Copy)]
enum Restated {
    /// The whole declaration as codegen reads it: the shape's type, its constraint traits,
    /// and every member with its target and traits.
    Exactly,
    /// The values the enumerated type admits — what codegen reads of an enum, which is not
    /// its member names.
    Values,
    /// The same values plus the one the service admits beyond the snapshot.
    ValuesAndTheLocalOne,
    /// The shape's type alone: a structure-typed member is validated and serialized through
    /// the nested Rust type's own schema, generated from the snapshot, so the overlay reads
    /// nothing below the type.
    TypeOnly,
}

/// Every shape the overlay declares, and how much of the snapshot's declaration it restates.
const RESTATEMENTS: &[(&str, Restated)] = &[
    (
        "com.amazonaws.firehose#CompressionFormat",
        Restated::ValuesAndTheLocalOne,
    ),
    // The four shapes whose `CompressionFormat` member a REQUEST carries.
    (
        "com.amazonaws.firehose#S3DestinationConfiguration",
        Restated::Exactly,
    ),
    (
        "com.amazonaws.firehose#S3DestinationUpdate",
        Restated::Exactly,
    ),
    (
        "com.amazonaws.firehose#ExtendedS3DestinationConfiguration",
        Restated::Exactly,
    ),
    (
        "com.amazonaws.firehose#ExtendedS3DestinationUpdate",
        Restated::Exactly,
    ),
    // The scalars those structures' members target, each with its own bound and pattern.
    ("com.amazonaws.firehose#RoleARN", Restated::Exactly),
    ("com.amazonaws.firehose#BucketARN", Restated::Exactly),
    ("com.amazonaws.firehose#Prefix", Restated::Exactly),
    ("com.amazonaws.firehose#ErrorOutputPrefix", Restated::Exactly),
    ("com.amazonaws.firehose#FileExtension", Restated::Exactly),
    ("com.amazonaws.firehose#CustomTimeZone", Restated::Exactly),
    // The other enumerated type they carry.
    ("com.amazonaws.firehose#S3BackupMode", Restated::Values),
    // The structures they target.
    ("com.amazonaws.firehose#BufferingHints", Restated::TypeOnly),
    (
        "com.amazonaws.firehose#EncryptionConfiguration",
        Restated::TypeOnly,
    ),
    (
        "com.amazonaws.firehose#CloudWatchLoggingOptions",
        Restated::TypeOnly,
    ),
    (
        "com.amazonaws.firehose#ProcessingConfiguration",
        Restated::TypeOnly,
    ),
    (
        "com.amazonaws.firehose#DataFormatConversionConfiguration",
        Restated::TypeOnly,
    ),
    (
        "com.amazonaws.firehose#DynamicPartitioningConfiguration",
        Restated::TypeOnly,
    ),
];

/// The `shapes` object of one model document.
fn model_shapes(document: &str) -> Value {
    serde_json::from_str::<Value>(document)
        .expect("the model is JSON")
        .get("shapes")
        .expect("the model carries a shapes object")
        .clone()
}

/// The traits one declaration states that codegen reads, as a map — empty where it states
/// none of them.
///
/// What is kept is the `smithy.api` namespace: the `@enumValue`, `@required`, `@length` and
/// `@pattern` traits the validating walk and the codec read. What is dropped is prose
/// documentation, which nothing reads off the overlay.
fn read_traits(declaration: &Value) -> Map<String, Value> {
    declaration["traits"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(trait_id, _)| trait_id.starts_with("smithy.api#"))
        .filter(|(trait_id, _)| trait_id.as_str() != "smithy.api#documentation")
        .map(|(trait_id, value)| (trait_id.clone(), value.clone()))
        .collect()
}

/// One member's declaration as codegen reads it: its target and the traits above.
fn member_as_read(declaration: &Value) -> Value {
    json!({
        "target": declaration["target"].clone(),
        "traits": Value::Object(read_traits(declaration)),
    })
}

/// One shape's declaration as codegen reads it: its type, its own traits, and each member.
fn shape_as_read(declaration: &Value) -> Value {
    let members: Map<String, Value> = declaration["members"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, member)| (name.clone(), member_as_read(member)))
        .collect();
    json!({
        "type": declaration["type"].clone(),
        "traits": Value::Object(read_traits(declaration)),
        "members": Value::Object(members),
    })
}

/// The wire values of one enumerated declaration, in the order it declares them: each
/// member's `@enumValue`, or its name where it declares none — the fallback codegen takes.
fn enum_values(declaration: &Value) -> Vec<String> {
    declaration["members"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, member)| {
            member["traits"]["smithy.api#enumValue"]
                .as_str()
                .unwrap_or(name)
                .to_string()
        })
        .collect()
}

#[test]
fn the_overlay_restates_the_snapshot_exactly_but_for_the_value_it_adds() {
    let snapshot = model_shapes(SNAPSHOT);
    let overlay = model_shapes(OVERLAY);

    // Every shape the overlay declares has a row, so a shape added to the overlay without
    // one cannot slip past these comparisons.
    let declared: Vec<&String> = overlay
        .as_object()
        .expect("the overlay carries shapes")
        .keys()
        .collect();
    for shape in &declared {
        assert!(
            RESTATEMENTS
                .iter()
                .any(|(restated, _)| *restated == shape.as_str()),
            "the overlay declares {shape}, which no row of this suite restates"
        );
    }
    assert_eq!(
        declared.len(),
        RESTATEMENTS.len(),
        "every row must name a shape the overlay declares, got {declared:?}"
    );

    for (shape, restated) in RESTATEMENTS {
        let published = &snapshot[shape];
        let local = &overlay[shape];
        assert!(
            !published.is_null(),
            "case {shape:?}: the overlay restates a shape the snapshot does not declare"
        );
        match restated {
            Restated::Exactly => {
                let (expected, actual) = (shape_as_read(published), shape_as_read(local));
                assert_eq!(
                    actual, expected,
                    "case {shape:?}: expected the snapshot's declaration {expected:?}, got \
                     {actual:?}"
                );
            }
            Restated::Values => {
                let (expected, actual) = (enum_values(published), enum_values(local));
                assert_eq!(
                    actual, expected,
                    "case {shape:?}: expected the values {expected:?}, got {actual:?}"
                );
            }
            Restated::ValuesAndTheLocalOne => {
                let (_, added) = LOCAL_VALUE;
                let mut expected = enum_values(published);
                assert!(
                    !expected.contains(&added.to_string()),
                    "case {shape:?}: the snapshot now declares {added} itself, so the local \
                     declaration should give way to the modelled shape, got {expected:?}"
                );
                expected.push(added.to_string());
                let mut actual = enum_values(local);
                expected.sort_unstable();
                actual.sort_unstable();
                assert_eq!(
                    actual, expected,
                    "case {shape:?}: expected the snapshot's values and {added}, got {actual:?}"
                );
            }
            Restated::TypeOnly => {
                assert_eq!(
                    local["type"], published["type"],
                    "case {shape:?}: expected the type {:?}, got {:?}",
                    published["type"], local["type"]
                );
                assert!(
                    local["members"].is_null(),
                    "case {shape:?}: a structure a member targets is restated by its type \
                     alone, got {:?}",
                    local["members"]
                );
            }
        }
    }

    // The catalogue the crate validates and reports against is the overlay's own value set,
    // so neither can drift from the other.
    let (compression_format, _) = LOCAL_VALUE;
    let mut declared_values = enum_values(&overlay[compression_format]);
    declared_values.sort_unstable();
    let mut catalogue: Vec<String> = ADMITTED_COMPRESSION_FORMATS
        .iter()
        .map(|value| (*value).to_string())
        .collect();
    catalogue.sort_unstable();
    assert_eq!(
        catalogue, declared_values,
        "the admitted catalogue must hold exactly the overlay's values, got \
         {ADMITTED_COMPRESSION_FORMATS:?}"
    );

    // And it is the snapshot's catalogue plus exactly the one value the overlay adds.
    let (_, added) = LOCAL_VALUE;
    let beyond: Vec<&&str> = ADMITTED_COMPRESSION_FORMATS
        .iter()
        .filter(|value| !COMPRESSION_FORMAT_VALUES.contains(*value))
        .collect();
    assert_eq!(
        beyond,
        vec![&added],
        "the catalogue must add exactly {added} to the snapshot's {COMPRESSION_FORMAT_VALUES:?}, \
         got {beyond:?}"
    );

    // Each restated structure still carries its compression member at that type, so the
    // added value really reaches every request member that takes a format.
    for (shape, restated) in RESTATEMENTS {
        if !matches!(restated, Restated::Exactly) || overlay[shape]["type"] != json!("structure") {
            continue;
        }
        let target = &overlay[shape]["members"]["CompressionFormat"]["target"];
        assert_eq!(
            target,
            &json!(compression_format),
            "case {shape:?}: expected its compression member to target \
             {compression_format}, got {target:?}"
        );
    }
}

// =============================================================================
// 2. Every admitted format is configured, on every member that carries one
// =============================================================================

/// One member a `CreateDeliveryStream` carries a compression format at: the destination
/// member of the request, the request that configures `format` there, and the path the
/// description reports the configured format at.
struct CreatePosition {
    case: &'static str,
    body: fn(&str) -> Value,
    /// Where the description reports the configured format, inside the stream's sole
    /// `DestinationDescription`.
    described_at: &'static str,
}

/// An extended Amazon S3 destination configuring `format`.
///
/// This helper and the three below it are `pub(crate)` so a sibling suite reaches a
/// compression format at the same members through the same request bodies.
pub(crate) fn extended_configuration(format: &str) -> Value {
    json!({
        "ExtendedS3DestinationConfiguration": {
            "RoleARN": ROLE_ARN,
            "BucketARN": BUCKET_ARN,
            "CompressionFormat": format,
        },
    })
}

/// The deprecated Amazon S3 destination configuring `format`.
pub(crate) fn legacy_configuration(format: &str) -> Value {
    json!({
        "S3DestinationConfiguration": {
            "RoleARN": ROLE_ARN,
            "BucketARN": BUCKET_ARN,
            "CompressionFormat": format,
        },
    })
}

/// An extended destination whose BACKUP configuration asks for `format`, one structure
/// deeper than the destination's own member.
pub(crate) fn backup_configuration(format: &str) -> Value {
    json!({
        "ExtendedS3DestinationConfiguration": {
            "RoleARN": ROLE_ARN,
            "BucketARN": BUCKET_ARN,
            "S3BackupMode": "Enabled",
            "S3BackupConfiguration": {
                "RoleARN": ROLE_ARN,
                "BucketARN": BUCKET_ARN,
                "CompressionFormat": format,
            },
        },
    })
}

/// A Splunk destination whose backing Amazon S3 configuration asks for `format`: the same
/// type under another destination entirely.
pub(crate) fn splunk_configuration(format: &str) -> Value {
    json!({
        "SplunkDestinationConfiguration": {
            "HECEndpoint": "https://splunk.example.com:8088",
            "HECEndpointType": "Raw",
            "HECToken": "hec-token",
            "S3Configuration": {
                "RoleARN": ROLE_ARN,
                "BucketARN": BUCKET_ARN,
                "CompressionFormat": format,
            },
        },
    })
}

/// Every member a create carries a compression format at.
fn create_positions() -> Vec<CreatePosition> {
    vec![
        CreatePosition {
            case: "an extended Amazon S3 destination",
            body: extended_configuration,
            described_at: "ExtendedS3DestinationDescription/CompressionFormat",
        },
        CreatePosition {
            case: "the deprecated Amazon S3 destination",
            body: legacy_configuration,
            described_at: "S3DestinationDescription/CompressionFormat",
        },
        CreatePosition {
            case: "a destination's backup configuration",
            body: backup_configuration,
            described_at: "ExtendedS3DestinationDescription/S3BackupDescription\
                           /CompressionFormat",
        },
        CreatePosition {
            case: "the Amazon S3 configuration backing a Splunk destination",
            body: splunk_configuration,
            described_at: "SplunkDestinationDescription/S3DestinationDescription\
                           /CompressionFormat",
        },
    ]
}

/// The `DeliveryStreamDescription` of `stream`.
async fn describe(emulator: &Emulator, case: &str, stream: &str) -> Value {
    let (status, described) = emulator
        .call(
            "DescribeDeliveryStream",
            json!({ "DeliveryStreamName": stream }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {stream} to be described, got {described:?}"
    );
    described["DeliveryStreamDescription"].clone()
}

#[tokio::test]
async fn every_admitted_format_can_be_configured_at_every_member_that_carries_one() {
    let emulator = Emulator::new();

    for (ordinal, format) in ADMITTED_COMPRESSION_FORMATS.iter().enumerate() {
        for (index, position) in create_positions().into_iter().enumerate() {
            let case = format!("{format} on {}", position.case);
            let stream = format!("admitted-{ordinal}-{index}");
            let mut request = (position.body)(format);
            request["DeliveryStreamName"] = json!(&stream);
            let (status, created) = emulator.call("CreateDeliveryStream", request).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the create to be admitted, got {created:?}"
            );

            let described = describe(&emulator, &case, &stream).await;
            let reported = at(&described["Destinations"][0], position.described_at);
            assert_eq!(
                reported,
                &json!(format),
                "case {case:?}: expected {} of the stream's destination to report the \
                 configured format, got {reported:?}",
                position.described_at
            );
        }
    }
}

/// One member an `UpdateDestination` carries a compression format at: what the stream was
/// created with, the update member, and where the description reports the new format.
struct UpdatePosition {
    case: &'static str,
    /// The create that puts the stream there, without its name.
    created: fn(&str) -> Value,
    /// The `UpdateDestination` member carrying the update.
    update_member: &'static str,
    /// Where the description reports the updated format, inside the stream's sole
    /// `DestinationDescription`.
    described_at: &'static str,
}

/// Every member an update carries a compression format at.
fn update_positions() -> Vec<UpdatePosition> {
    vec![
        UpdatePosition {
            case: "an extended Amazon S3 update",
            created: extended_configuration,
            update_member: "ExtendedS3DestinationUpdate",
            described_at: "ExtendedS3DestinationDescription/CompressionFormat",
        },
        UpdatePosition {
            case: "the deprecated Amazon S3 update",
            created: legacy_configuration,
            update_member: "S3DestinationUpdate",
            described_at: "S3DestinationDescription/CompressionFormat",
        },
    ]
}

/// The format every updated stream is created with, so each case really MOVES the member it
/// updates: the documented default, which no row below asks for again.
const CREATED_WITH: &str = "UNCOMPRESSED";

#[tokio::test]
async fn every_admitted_format_can_be_updated_onto_a_stream_and_is_reported_back() {
    let emulator = Emulator::new();

    // Every stream is created before any of them is awaited, so the suite waits out ONE
    // clock-owed CREATING -> ACTIVE span rather than one per case. Only an ACTIVE stream
    // takes an update.
    let mut legs: Vec<(String, String, &str, &'static str, &'static str)> = Vec::new();
    for (ordinal, format) in ADMITTED_COMPRESSION_FORMATS.iter().enumerate() {
        if *format == CREATED_WITH {
            continue;
        }
        for (index, position) in update_positions().into_iter().enumerate() {
            let case = format!("{format} on {}", position.case);
            let stream = format!("updated-{ordinal}-{index}");
            let mut request = (position.created)(CREATED_WITH);
            request["DeliveryStreamName"] = json!(&stream);
            let (status, created) = emulator.call("CreateDeliveryStream", request).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the create to be admitted, got {created:?}"
            );
            legs.push((
                case,
                stream,
                format,
                position.update_member,
                position.described_at,
            ));
        }
    }

    for (case, stream, format, update_member, described_at) in &legs {
        emulator.await_active(stream).await;
        let described = describe(&emulator, case, stream).await;
        let version = described["VersionId"].as_str().unwrap_or_default().to_string();
        let destination_id = described["Destinations"][0]["DestinationId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let mut request = json!({
            "DeliveryStreamName": stream,
            "CurrentDeliveryStreamVersionId": version,
            "DestinationId": destination_id,
        });
        request[*update_member] = json!({ "CompressionFormat": format });
        let (status, updated) = emulator.call("UpdateDestination", request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the update to be admitted, got {updated:?}"
        );

        let described = describe(&emulator, case, stream).await;
        let reported = at(&described["Destinations"][0], described_at);
        assert_eq!(
            reported,
            &json!(format),
            "case {case:?}: expected {described_at} of the stream's destination to report the \
             updated format, got {reported:?}"
        );
    }
}

// =============================================================================
// 3. A value outside the catalogue is refused with the whole set stated
// =============================================================================

/// One refused request: the operation, the request, and the member path the clause names.
struct Refusal {
    case: &'static str,
    operation: &'static str,
    body: Value,
    path: &'static str,
}

/// Every refusal row: one value outside the catalogue per member that carries a format,
/// each value spelled a different way.
fn refusals() -> Vec<Refusal> {
    vec![
        Refusal {
            case: "a format the service does not take, on an extended destination",
            operation: "CreateDeliveryStream",
            body: {
                let mut body = extended_configuration("BROTLI");
                body["DeliveryStreamName"] = json!("outside-extended");
                body
            },
            path: "extendedS3DestinationConfiguration.compressionFormat",
        },
        Refusal {
            case: "the admitted value miscased, on the deprecated destination",
            operation: "CreateDeliveryStream",
            body: {
                let mut body = legacy_configuration("zstd");
                body["DeliveryStreamName"] = json!("outside-legacy");
                body
            },
            path: "s3DestinationConfiguration.compressionFormat",
        },
        Refusal {
            case: "the empty string, on a backup configuration",
            operation: "CreateDeliveryStream",
            body: {
                let mut body = backup_configuration("");
                body["DeliveryStreamName"] = json!("outside-backup");
                body
            },
            path: "extendedS3DestinationConfiguration.s3BackupConfiguration.compressionFormat",
        },
        Refusal {
            case: "an admitted value with a trailing space, nested under a Splunk destination",
            operation: "CreateDeliveryStream",
            body: {
                let mut body = splunk_configuration("ZSTD ");
                body["DeliveryStreamName"] = json!("outside-splunk");
                body
            },
            path: "splunkDestinationConfiguration.s3Configuration.compressionFormat",
        },
        Refusal {
            case: "a value of another enumerated type, on an extended update",
            operation: "UpdateDestination",
            body: json!({
                "DeliveryStreamName": "outside-update",
                "CurrentDeliveryStreamVersionId": "1",
                "DestinationId": "destinationId-000000000001",
                "ExtendedS3DestinationUpdate": { "CompressionFormat": "ZLIB" },
            }),
            path: "extendedS3DestinationUpdate.compressionFormat",
        },
        Refusal {
            case: "a format the service does not take, on the deprecated update",
            operation: "UpdateDestination",
            body: json!({
                "DeliveryStreamName": "outside-legacy-update",
                "CurrentDeliveryStreamVersionId": "1",
                "DestinationId": "destinationId-000000000001",
                "S3DestinationUpdate": { "CompressionFormat": "LZ4" },
            }),
            path: "s3DestinationUpdate.compressionFormat",
        },
    ]
}

#[tokio::test]
async fn a_format_outside_the_catalogue_is_refused_with_the_whole_catalogue_stated() {
    let emulator = Emulator::new();

    for refusal in refusals() {
        let (status, refused) = emulator.call(refusal.operation, refusal.body).await;
        assert_eq!(
            status, 400,
            "case {:?}: expected HTTP 400, got {status} with {refused:?}",
            refusal.case
        );
        let code = error_code(&refused);
        assert_eq!(
            code, VALIDATION_EXCEPTION,
            "case {:?}: expected {VALIDATION_EXCEPTION}, got {code:?} with {refused:?}",
            refusal.case
        );

        let actual = error_message(&refused);
        let expected = format!(
            "1 validation error detected: Value at '{}' failed to satisfy constraint: \
             Member must satisfy enum value set: [{STATED_LISTING}]",
            refusal.path
        );
        assert_eq!(
            actual, expected,
            "case {:?}: expected {expected:?}, got {actual:?}",
            refusal.case
        );

        // The listing is the catalogue re-ordered: every admitted value once, and nothing
        // the service does not admit.
        let mut listed: Vec<&str> = STATED_LISTING.split(", ").collect();
        let stated = listed.len();
        listed.sort_unstable();
        listed.dedup();
        let mut admitted: Vec<&str> = ADMITTED_COMPRESSION_FORMATS.to_vec();
        admitted.sort_unstable();
        assert_eq!(
            (listed.len(), listed.clone()),
            (stated, admitted.clone()),
            "case {:?}: expected the clause to state the catalogue {admitted:?}, got \
             {actual:?}",
            refusal.case
        );
    }
}

// =============================================================================
// 4. The format the overlay adds is a format this emulator really writes
// =============================================================================

/// The records one ZSTD destination is given, long enough that an encoder has something to
/// do with them.
const RECORDS: [&str; 2] = [
    "{\"event\":\"zstd-one\",\"payload\":\"cccccccccccccccccccccccccccc\"}",
    "{\"event\":\"zstd-two\",\"payload\":\"dddddddddddddddddddddddddddd\"}",
];

#[tokio::test]
async fn a_destination_asking_for_the_added_format_delivers_an_object_in_it() {
    let emulator = crate::destination_delivery::Emulator::new();
    let bucket = "added-format-bucket";
    let prefix = "zstd/";
    let stream = "added-format-stream";
    emulator.create_bucket(bucket).await;

    emulator
        .firehose_ok(
            "CreateDeliveryStream",
            json!({
                "DeliveryStreamName": stream,
                "DeliveryStreamType": "DirectPut",
                "ExtendedS3DestinationConfiguration": {
                    "RoleARN": ROLE_ARN,
                    "BucketARN": format!("arn:aws:s3:::{bucket}"),
                    "Prefix": prefix,
                    "CompressionFormat": "ZSTD",
                    // The shortest wait `IntervalInSeconds` admits (published range
                    // 0..900): this case is about the object's bytes, not about how long
                    // its buffer is held.
                    "BufferingHints": { "SizeInMBs": 1, "IntervalInSeconds": 0 },
                },
            }),
        )
        .await;
    emulator.await_active(stream).await;

    let records: Vec<Vec<u8>> = RECORDS
        .iter()
        .map(|record| record.as_bytes().to_vec())
        .collect();
    let (status, put) = emulator.put_batch(stream, &records).await;
    assert_eq!(status, 200, "the put must be accepted, got {put:?}");

    let keys = emulator.delivered_keys("ZSTD", bucket, 1).await;
    let key = keys
        .first()
        .unwrap_or_else(|| panic!("expected one delivered object under {prefix}, got {keys:?}"));
    assert!(
        key.ends_with(".zst"),
        "expected the delivered key to carry the format's own extension, got {key:?}"
    );

    // The bytes are a zstd frame, read back with the maintained decoder — which is what
    // makes this a statement about the FORMAT and not about this emulator's own encoder.
    let body = emulator.object(bucket, key).await;
    let mut decoded = Vec::new();
    ruzstd::decoding::StreamingDecoder::new(body.as_slice())
        .expect("a ZSTD object must open")
        .read_to_end(&mut decoded)
        .expect("a ZSTD object must decode");
    assert_eq!(
        String::from_utf8_lossy(&decoded),
        RECORDS.concat(),
        "expected the object to hold the records put, got a {}-byte frame",
        body.len()
    );
}
