// SPDX-License-Identifier: CC0-1.0

//! The destination settings `UpdateDestination` may NOT move, over the real `awsJson1_1`
//! wire.
//!
//! An update merges what it carries over the destination a stream already holds, but two of
//! the parameters it may carry are settings the service does not let a running stream move in
//! every direction, and the model states each on the update member that carries it:
//!
//! * whether dynamic partitioning is in force cannot be switched either way, so an update
//!   whose `DynamicPartitioningConfiguration.Enabled` differs from the one in force is
//!   refused;
//! * the Amazon S3 backup a destination performs may only be WIDENED — "You can update a
//!   Firehose stream to enable Amazon S3 backup if it is disabled. If backup is enabled, you
//!   can't update the Firehose stream to disable it"
//!   (`ExtendedS3DestinationUpdate$S3BackupMode`, `RedshiftDestinationUpdate$S3BackupMode`),
//!   "You can update this backup mode from `FailedEventsOnly` to `AllEvents`. You can't
//!   update it from `AllEvents` to `FailedEventsOnly`"
//!   (`SplunkDestinationUpdate$S3BackupMode`), "Once you set the mode as `AllData`, you can
//!   not change it to `FailedDataOnly`" (`SnowflakeDestinationUpdate$S3BackupMode`).
//!
//! Both are asserted as one rule over a TABLE spanning the destination kinds whose model
//! states it, each direction of each setting, and the kinds and directions it does not cover:
//! a refused update answers `InvalidArgumentException` and leaves the destination
//! configuration and the stream's `VersionId` exactly as they were, while an update that only
//! restates a setting, or widens the backup, is applied and moves the version on.

use serde_json::{json, Value};

use crate::delivery_stream_lifecycle::{
    at, error_code, error_message, s3_configuration, snowflake_private_key, Emulator, BUCKET_ARN,
    ROLE_ARN,
};

/// One row: a destination created one way, one update of the same destination type, and what
/// the stream must report once the call has been answered.
struct Case {
    case: &'static str,
    stream: &'static str,
    /// The `CreateDeliveryStream` member carrying the destination.
    config_member: &'static str,
    config: Value,
    /// The `UpdateDestination` member carrying the update.
    update_member: &'static str,
    update: Value,
    /// The message the change is refused with, or `None` for a change an update may make.
    refused_with: Option<String>,
    /// The `DestinationDescription` member the destination is reported under.
    description_member: &'static str,
    /// `(path inside that member, value)` the description must report AFTER the call: the
    /// setting still in force for a refused change, the new one for an applied update.
    reported: Vec<(&'static str, Value)>,
}

/// The refusal a dynamic-partitioning switch earns, in either direction. Wholly fixed text:
/// it names the setting that cannot be moved and no value of the request.
const DYNAMIC_PARTITIONING: &str =
    "Enabling or disabling Dynamic Partitioning is not supported at the moment";

/// The refusal a switched-off Amazon S3 backup earns, for the destination kinds whose
/// narrowest mode performs no backup at all. Wholly fixed text.
const DISABLED_BACKUP: &str = "Disabling S3 backup is not currently supported.";

/// The refusal a NARROWED Amazon S3 backup earns, for the kinds whose modes select which
/// records are backed up: the mode in force and the mode asked for.
fn narrowed_backup(in_force: &str, requested: &str) -> String {
    format!("Changing S3BackupMode from {in_force} to {requested} is not currently supported.")
}

/// An extended Amazon S3 destination that partitions what it delivers dynamically, with
/// `enabled` as its `DynamicPartitioningConfiguration.Enabled` (or none at all for `None`).
///
/// It carries the metadata-extraction processor that derives the partition keys, so the
/// configuration is one a stream really delivers under rather than a bare flag.
fn partitioned_destination(enabled: Option<bool>) -> Value {
    let mut config = json!({
        "RoleARN": ROLE_ARN,
        "BucketARN": BUCKET_ARN,
        "Prefix": "raw/",
        "ProcessingConfiguration": {
            "Enabled": true,
            "Processors": [{
                "Type": "MetadataExtraction",
                "Parameters": [
                    {
                        "ParameterName": "MetadataExtractionQuery",
                        "ParameterValue": "{tenant:.tenant}",
                    },
                    { "ParameterName": "JsonParsingEngine", "ParameterValue": "JQ-1.6" },
                ],
            }],
        },
    });
    if let Some(enabled) = enabled {
        config["DynamicPartitioningConfiguration"] = json!({
            "Enabled": enabled,
            "RetryOptions": { "DurationInSeconds": 300 },
        });
    }
    config
}

/// The JDBC URL an Amazon Redshift destination is reached at.
fn redshift_url() -> &'static str {
    "jdbc:redshift://example-cluster.abc123.us-west-2.redshift.amazonaws.com:5439/dev"
}

/// The table. The rows differ along what the rule generalises over: which setting is moved,
/// which direction it is moved in, which destination kind holds it (the kinds whose update
/// member documents a one-way backup mode, and one that documents none), and whether the
/// setting is held explicitly or left at its default.
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "dynamic partitioning switched off",
            stream: "dp-off",
            config_member: "ExtendedS3DestinationConfiguration",
            config: partitioned_destination(Some(true)),
            update_member: "ExtendedS3DestinationUpdate",
            update: json!({ "DynamicPartitioningConfiguration": { "Enabled": false } }),
            refused_with: Some(DYNAMIC_PARTITIONING.to_string()),
            description_member: "ExtendedS3DestinationDescription",
            reported: vec![("DynamicPartitioningConfiguration/Enabled", json!(true))],
        },
        Case {
            case: "dynamic partitioning switched on where it was left out",
            stream: "dp-on-from-absent",
            config_member: "ExtendedS3DestinationConfiguration",
            config: partitioned_destination(None),
            update_member: "ExtendedS3DestinationUpdate",
            update: json!({ "DynamicPartitioningConfiguration": { "Enabled": true } }),
            refused_with: Some(DYNAMIC_PARTITIONING.to_string()),
            description_member: "ExtendedS3DestinationDescription",
            reported: vec![("DynamicPartitioningConfiguration", Value::Null)],
        },
        Case {
            case: "dynamic partitioning switched on where it was configured off",
            stream: "dp-on-from-off",
            config_member: "ExtendedS3DestinationConfiguration",
            config: partitioned_destination(Some(false)),
            update_member: "ExtendedS3DestinationUpdate",
            update: json!({
                "DynamicPartitioningConfiguration": { "Enabled": true },
                "Prefix": "partitioned/",
            }),
            refused_with: Some(DYNAMIC_PARTITIONING.to_string()),
            description_member: "ExtendedS3DestinationDescription",
            reported: vec![
                ("DynamicPartitioningConfiguration/Enabled", json!(false)),
                ("Prefix", json!("raw/")),
            ],
        },
        Case {
            case: "the plain Amazon S3 spelling promoted with dynamic partitioning on",
            stream: "dp-on-from-plain-s3",
            config_member: "S3DestinationConfiguration",
            config: s3_configuration(),
            update_member: "ExtendedS3DestinationUpdate",
            update: json!({ "DynamicPartitioningConfiguration": { "Enabled": true } }),
            refused_with: Some(DYNAMIC_PARTITIONING.to_string()),
            description_member: "S3DestinationDescription",
            reported: vec![("Prefix", json!("raw/"))],
        },
        Case {
            case: "dynamic partitioning restated as it stands while a prefix changes",
            stream: "dp-restated-on",
            config_member: "ExtendedS3DestinationConfiguration",
            config: partitioned_destination(Some(true)),
            update_member: "ExtendedS3DestinationUpdate",
            update: json!({
                "DynamicPartitioningConfiguration": {
                    "Enabled": true,
                    "RetryOptions": { "DurationInSeconds": 120 },
                },
                "Prefix": "partitioned/",
            }),
            refused_with: None,
            description_member: "ExtendedS3DestinationDescription",
            reported: vec![
                ("DynamicPartitioningConfiguration/Enabled", json!(true)),
                (
                    "DynamicPartitioningConfiguration/RetryOptions/DurationInSeconds",
                    json!(120),
                ),
                ("Prefix", json!("partitioned/")),
            ],
        },
        Case {
            case: "dynamic partitioning stated as off where it was left out",
            stream: "dp-restated-off",
            config_member: "ExtendedS3DestinationConfiguration",
            config: partitioned_destination(None),
            update_member: "ExtendedS3DestinationUpdate",
            update: json!({
                "DynamicPartitioningConfiguration": { "Enabled": false },
                "Prefix": "flat/",
            }),
            refused_with: None,
            description_member: "ExtendedS3DestinationDescription",
            reported: vec![
                ("DynamicPartitioningConfiguration/Enabled", json!(false)),
                ("Prefix", json!("flat/")),
            ],
        },
        Case {
            case: "an extended Amazon S3 backup turned off",
            stream: "backup-off-extended-s3",
            config_member: "ExtendedS3DestinationConfiguration",
            config: json!({
                "RoleARN": ROLE_ARN,
                "BucketARN": BUCKET_ARN,
                "S3BackupMode": "Enabled",
                "S3BackupConfiguration": s3_configuration(),
            }),
            update_member: "ExtendedS3DestinationUpdate",
            update: json!({ "S3BackupMode": "Disabled" }),
            refused_with: Some(DISABLED_BACKUP.to_string()),
            description_member: "ExtendedS3DestinationDescription",
            reported: vec![("S3BackupMode", json!("Enabled"))],
        },
        Case {
            case: "an extended Amazon S3 backup turned on",
            stream: "backup-on-extended-s3",
            config_member: "ExtendedS3DestinationConfiguration",
            config: json!({ "RoleARN": ROLE_ARN, "BucketARN": BUCKET_ARN }),
            update_member: "ExtendedS3DestinationUpdate",
            update: json!({
                "S3BackupMode": "Enabled",
                "S3BackupUpdate": s3_configuration(),
            }),
            refused_with: None,
            description_member: "ExtendedS3DestinationDescription",
            reported: vec![
                ("S3BackupMode", json!("Enabled")),
                ("S3BackupDescription/BucketARN", json!(BUCKET_ARN)),
            ],
        },
        Case {
            case: "an Amazon Redshift backup turned off",
            stream: "backup-off-redshift",
            config_member: "RedshiftDestinationConfiguration",
            config: json!({
                "RoleARN": ROLE_ARN,
                "ClusterJDBCURL": redshift_url(),
                "CopyCommand": { "DataTableName": "events" },
                "S3Configuration": s3_configuration(),
                "S3BackupMode": "Enabled",
                "S3BackupConfiguration": s3_configuration(),
            }),
            update_member: "RedshiftDestinationUpdate",
            update: json!({ "S3BackupMode": "Disabled" }),
            refused_with: Some(DISABLED_BACKUP.to_string()),
            description_member: "RedshiftDestinationDescription",
            reported: vec![("S3BackupMode", json!("Enabled"))],
        },
        Case {
            case: "a Splunk backup narrowed to the failed events",
            stream: "backup-narrowed-splunk",
            config_member: "SplunkDestinationConfiguration",
            config: json!({
                "HECEndpoint": "https://splunk.example.com:8088",
                "HECEndpointType": "Event",
                "HECToken": "hec-token",
                "S3Configuration": s3_configuration(),
                "S3BackupMode": "AllEvents",
            }),
            update_member: "SplunkDestinationUpdate",
            update: json!({ "S3BackupMode": "FailedEventsOnly" }),
            refused_with: Some(narrowed_backup("AllEvents", "FailedEventsOnly")),
            description_member: "SplunkDestinationDescription",
            reported: vec![("S3BackupMode", json!("AllEvents"))],
        },
        Case {
            case: "a Splunk backup widened from its default to every event",
            stream: "backup-widened-splunk",
            config_member: "SplunkDestinationConfiguration",
            config: json!({
                "HECEndpoint": "https://splunk.example.com:8088",
                "HECEndpointType": "Raw",
                "HECToken": "hec-token",
                "S3Configuration": s3_configuration(),
            }),
            update_member: "SplunkDestinationUpdate",
            update: json!({ "S3BackupMode": "AllEvents" }),
            refused_with: None,
            description_member: "SplunkDestinationDescription",
            reported: vec![("S3BackupMode", json!("AllEvents"))],
        },
        Case {
            case: "a Snowflake backup narrowed to the failed data",
            stream: "backup-narrowed-snowflake",
            config_member: "SnowflakeDestinationConfiguration",
            config: json!({
                "AccountUrl": "my-account-id.snowflakecomputing.com",
                "PrivateKey": snowflake_private_key(),
                "User": "loader",
                "Database": "analytics",
                "Schema": "public",
                "Table": "events",
                "RoleARN": ROLE_ARN,
                "S3Configuration": s3_configuration(),
                "S3BackupMode": "AllData",
            }),
            update_member: "SnowflakeDestinationUpdate",
            update: json!({ "S3BackupMode": "FailedDataOnly" }),
            refused_with: Some(narrowed_backup("AllData", "FailedDataOnly")),
            description_member: "SnowflakeDestinationDescription",
            reported: vec![("S3BackupMode", json!("AllData"))],
        },
        Case {
            // The one kind whose update member documents NO such rule
            // (`HttpEndpointDestinationUpdate$S3BackupMode` describes the two modes and
            // states no direction), so the same narrowing is applied there.
            case: "an HTTP endpoint backup narrowed to the failed data",
            stream: "backup-narrowed-http-endpoint",
            config_member: "HttpEndpointDestinationConfiguration",
            config: json!({
                "EndpointConfiguration": {
                    "Url": "https://example.com/firehose",
                    "Name": "example",
                },
                "S3Configuration": s3_configuration(),
                "S3BackupMode": "AllData",
            }),
            update_member: "HttpEndpointDestinationUpdate",
            update: json!({ "S3BackupMode": "FailedDataOnly" }),
            refused_with: None,
            description_member: "HttpEndpointDestinationDescription",
            reported: vec![("S3BackupMode", json!("FailedDataOnly"))],
        },
    ]
}

/// Create `stream` with `config` as its sole destination.
async fn create(emulator: &Emulator, stream: &str, member: &str, config: Value) {
    let mut request = json!({ "DeliveryStreamName": stream });
    request[member] = config;
    let (status, created) = emulator.call("CreateDeliveryStream", request).await;
    assert_eq!(status, 200, "create {stream}: got {created:?}");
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

/// Call `UpdateDestination` with `member`: `update` against `version` and `destination_id`.
async fn update_destination(
    emulator: &Emulator,
    stream: &str,
    version: &str,
    destination_id: &str,
    member: &str,
    update: Value,
) -> (u16, Value) {
    let mut request = json!({
        "DeliveryStreamName": stream,
        "CurrentDeliveryStreamVersionId": version,
        "DestinationId": destination_id,
    });
    request[member] = update;
    emulator.call("UpdateDestination", request).await
}

/// The stream's `VersionId` as the number it spells.
fn version_of(description: &Value) -> u64 {
    description["VersionId"]
        .as_str()
        .and_then(|version| version.parse().ok())
        .unwrap_or_else(|| panic!("expected a numeric VersionId in {description:?}"))
}

/// The id of the stream's sole destination.
fn destination_id_of(description: &Value) -> String {
    description["Destinations"][0]["DestinationId"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a destination id in {description:?}"))
        .to_string()
}

#[tokio::test]
async fn a_one_way_destination_setting_cannot_be_moved_back_and_a_refusal_changes_nothing() {
    let emulator = Emulator::new();
    let cases = cases();

    // Every stream is created before any is waited on, so the one CREATING -> ACTIVE span
    // the clock owes a fresh stream is waited out once for the whole table.
    for case in &cases {
        create(&emulator, case.stream, case.config_member, case.config.clone()).await;
    }
    for case in &cases {
        emulator.await_active(case.stream).await;
    }

    for case in &cases {
        let before = describe(&emulator, case.stream).await;
        let version = version_of(&before);
        let destination_id = destination_id_of(&before);

        let (status, body) = update_destination(
            &emulator,
            case.stream,
            &version.to_string(),
            &destination_id,
            case.update_member,
            case.update.clone(),
        )
        .await;
        let after = describe(&emulator, case.stream).await;

        match case.refused_with.as_deref() {
            Some(message) => {
                assert_eq!(
                    status, 400,
                    "case {:?}: expected HTTP 400, got {status} with {body:?}",
                    case.case
                );
                assert_eq!(
                    error_code(&body),
                    "InvalidArgumentException",
                    "case {:?}: expected InvalidArgumentException, got {body:?}",
                    case.case
                );
                assert_eq!(
                    error_message(&body),
                    message,
                    "case {:?}: expected the refusal to read {message:?}, got {body:?}",
                    case.case
                );
                // A refused update consumes no version and rewrites no destination.
                assert_eq!(
                    version_of(&after),
                    version,
                    "case {:?}: expected VersionId to stay {version}, got {:?}",
                    case.case,
                    after["VersionId"]
                );
                assert_eq!(
                    after["Destinations"], before["Destinations"],
                    "case {:?}: expected the destinations to be untouched, got {:?}",
                    case.case, after["Destinations"]
                );
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {:?}: expected HTTP 200, got {status} with {body:?}",
                    case.case
                );
                assert_eq!(
                    version_of(&after),
                    version + 1,
                    "case {:?}: expected VersionId to reach {}, got {:?}",
                    case.case,
                    version + 1,
                    after["VersionId"]
                );
            }
        }

        let destination = after["Destinations"][0][case.description_member].clone();
        for (path, expected) in &case.reported {
            assert_eq!(
                at(&destination, path),
                expected,
                "case {:?}: expected {path} to be {expected:?}, got {:?}",
                case.case,
                at(&destination, path)
            );
        }
    }
}

#[tokio::test]
async fn the_version_a_refused_update_did_not_consume_still_updates_the_stream() {
    let emulator = Emulator::new();
    let stream = "version-survives-a-refusal";
    create(
        &emulator,
        stream,
        "ExtendedS3DestinationConfiguration",
        partitioned_destination(Some(true)),
    )
    .await;
    emulator.await_active(stream).await;

    let before = describe(&emulator, stream).await;
    let version = version_of(&before);
    let destination_id = destination_id_of(&before);

    // The refused switch.
    let (status, refused) = update_destination(
        &emulator,
        stream,
        &version.to_string(),
        &destination_id,
        "ExtendedS3DestinationUpdate",
        json!({ "DynamicPartitioningConfiguration": { "Enabled": false } }),
    )
    .await;
    assert_eq!(
        status, 400,
        "expected the switch to be refused, got {status} with {refused:?}"
    );

    // The version a client read before it is still the stream's, so the update it makes
    // next is applied against the same token rather than failing the version check.
    let (status, applied) = update_destination(
        &emulator,
        stream,
        &version.to_string(),
        &destination_id,
        "ExtendedS3DestinationUpdate",
        json!({ "Prefix": "partitioned/" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected the next update at version {version} to be applied, got {status} with \
         {applied:?}"
    );

    let after = describe(&emulator, stream).await;
    assert_eq!(
        version_of(&after),
        version + 1,
        "expected VersionId to reach {}, got {:?}",
        version + 1,
        after["VersionId"]
    );
    let destination = after["Destinations"][0]["ExtendedS3DestinationDescription"].clone();
    assert_eq!(
        destination["Prefix"],
        json!("partitioned/"),
        "expected the applied update's prefix, got {destination:?}"
    );
    assert_eq!(
        at(&destination, "DynamicPartitioningConfiguration/Enabled"),
        &json!(true),
        "expected dynamic partitioning to stay in force, got {destination:?}"
    );
}
