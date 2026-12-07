// SPDX-License-Identifier: CC0-1.0

//! WHICH Data Catalog an Apache Iceberg destination addresses, and what an Iceberg-to-Iceberg
//! `UpdateDestination` does — both driven over the real `awsJson1_1` wire with Firehose, Amazon
//! S3 and Glue mounted on one shared engine.
//!
//! Two rules are asserted here, each over a SET of inputs rather than over one request:
//!
//! 1. the Data Catalog an Iceberg destination reads its destination tables from is the catalog
//!    the ARN of its `CatalogConfiguration` addresses — "you must specify the ARN in the format
//!    `arn:aws:glue:region:account-id:catalog`" (`CatalogConfiguration$CatalogARN`) — and a Data
//!    Catalog is a REGIONAL resource, so a configuration naming a catalog of a Region other than
//!    the one serving the call resolves no destination table at all and is refused with
//!    `InvalidArgumentException` (HTTP 400) and the sentence Firehose words for a destination
//!    table it cannot read. That holds for the create that WRITES such a destination, which then
//!    registers no stream, and for the update that REWRITES one, which then leaves the stored
//!    destination and the stream's `VersionId` exactly as they were; it holds whichever tables
//!    the configuration lists, and whether or not it asks Firehose to create them itself;
//! 2. an `IcebergDestinationUpdate` on a stored Iceberg destination is NOT a destination-type
//!    change: "if the destination type is the same, Firehose merges the configuration parameters
//!    specified with the destination configuration that already exists" (`UpdateDestination`), so
//!    an update carrying only a corrected `DestinationTableConfigurationList` is accepted with
//!    HTTP 200 and an EMPTY body, the stream's `VersionId` advances and the stream stays
//!    `ACTIVE`, and what the destination then reports is the merge: the corrected tables, with
//!    every parameter the update did not carry kept. Because the version id is what guards that
//!    merge ("the service updates the configuration only if the existing configuration has a
//!    version ID that matches"), the SAME request sent a second time now names a version the
//!    stream has left behind and is refused with `ConcurrentModificationException` (HTTP 400),
//!    with the destination keeping what the accepted update wrote.
//!
//! No case here waits for a fixed time: a stream is polled until it reports `ACTIVE`.

use serde_json::{json, Value};

use crate::delivery_stream_lifecycle::{at, error_code, error_message, REGION, ROLE_ARN};
use crate::destination_delivery::Emulator;
use crate::format_conversion_delivery::create_database;
use crate::parquet_serializer_parameters::await_active;

/// The error code this operation's own argument faults carry.
const INVALID_ARGUMENT: &str = "InvalidArgumentException";

/// The error code a conditional update whose version id is not the stream's carries.
const CONCURRENT_MODIFICATION: &str = "ConcurrentModificationException";

/// The error code a read of a stream this account does not hold carries.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The bucket every destination of this suite backs its failed records up to.
const BUCKET: &str = "iceberg-catalog-region-bucket";

/// The Glue database every destination table of this suite lives in.
const DATABASE: &str = "iceberg_catalog_region_db";

/// Firehose's sentence for a destination table it could not read out of the Data Catalog. Fixed
/// text whose only variable part is the role the read would have been made under, taken from the
/// request's own configuration.
fn unreadable_table(role_arn: &str) -> String {
    format!(
        "Role {role_arn} is not authorized to perform: glue:GetTable for the given table or \
         the table does not exist."
    )
}

/// The ARN of the account's own Data Catalog as addressed in `region`.
fn catalog_arn(region: &str) -> String {
    format!("arn:aws:glue:{region}:000000000000:catalog")
}

/// An `IcebergDestinationConfiguration` naming `tables` in the catalog `catalog` addresses.
///
/// `catalog` is the `CatalogARN` member, left out when `None`; `creates_tables` asks Firehose to
/// create the destination tables itself (`TableCreationConfiguration`).
fn iceberg_destination(
    catalog: Option<&str>,
    tables: &[&str],
    creates_tables: bool,
) -> Value {
    let listed: Vec<Value> = tables
        .iter()
        .map(|table| {
            json!({ "DestinationDatabaseName": DATABASE, "DestinationTableName": table })
        })
        .collect();
    let mut catalog_configuration = json!({});
    if let Some(catalog) = catalog {
        catalog_configuration["CatalogARN"] = json!(catalog);
    }
    let mut config = json!({
        "RoleARN": ROLE_ARN,
        "CatalogConfiguration": catalog_configuration,
        "DestinationTableConfigurationList": listed,
        "S3Configuration": {
            "RoleARN": ROLE_ARN,
            "BucketARN": format!("arn:aws:s3:::{BUCKET}"),
            "ErrorOutputPrefix": "errors/",
        },
    });
    if creates_tables {
        config["TableCreationConfiguration"] = json!({ "Enabled": true });
    }
    config
}

/// Create the Glue table `table` as an ICEBERG table of [`DATABASE`], through Glue's own wire.
async fn create_iceberg_table(emulator: &Emulator, table: &str) {
    let (status, answered) = emulator
        .json_rpc(
            "glue",
            "AWSGlue",
            "CreateTable",
            json!({
                "DatabaseName": DATABASE,
                "TableInput": {
                    "Name": table,
                    "TableType": "EXTERNAL_TABLE",
                    "StorageDescriptor": {
                        "Columns": [{ "Name": "id", "Type": "string" }],
                        "Location": format!("s3://{BUCKET}/iceberg/{table}/"),
                    },
                },
                "OpenTableFormatInput": { "IcebergInput": { "MetadataOperation": "CREATE" } },
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "the Iceberg table {table} must be created, got {answered:?}"
    );
}

/// The Glue database and the two Iceberg tables every case of this suite resolves against, in a
/// freshly built emulator.
async fn catalog_with_two_tables() -> Emulator {
    let emulator = Emulator::new();
    emulator.create_bucket(BUCKET).await;
    create_database(&emulator, DATABASE).await;
    create_iceberg_table(&emulator, FIRST_TABLE).await;
    create_iceberg_table(&emulator, SECOND_TABLE).await;
    emulator
}

/// The table a stream of this suite is created pointing at.
const FIRST_TABLE: &str = "first_events";

/// The table a corrective update repoints it to.
const SECOND_TABLE: &str = "second_events";

/// One create whose Iceberg destination names a Data Catalog: the catalog it names, and whether
/// the catalog read that create makes can be answered from the Region serving it.
struct CatalogRow {
    case: &'static str,
    /// The `CatalogARN` the destination carries, `None` to leave the member out.
    catalog: Option<String>,
    /// The destination tables the configuration lists.
    tables: &'static [&'static str],
    /// Whether the destination asks Firehose to create its tables itself.
    creates_tables: bool,
    /// Whether the create must be refused for the catalog it named.
    refused: bool,
}

/// The create cases.
///
/// The rows differ along what the rule generalises over: WHICH Region the catalog ARN addresses
/// (the one serving the call, and three others), whether the ARN names the account's Data Catalog
/// itself or a catalog resource inside it, which of the catalog's tables the configuration lists,
/// whether it asks Firehose to create that table itself, and whether it names a catalog at all.
///
/// Every row lists ONE destination table, because a destination that lists none routes its
/// records per record and is refused for that by a rule of its own before any catalog is read.
fn catalog_rows() -> Vec<CatalogRow> {
    vec![
        CatalogRow {
            case: "the Data Catalog of the Region serving the call",
            catalog: Some(catalog_arn(REGION)),
            tables: &[FIRST_TABLE],
            creates_tables: false,
            refused: false,
        },
        CatalogRow {
            case: "no CatalogARN at all, which is this Region's own catalog",
            catalog: None,
            tables: &[FIRST_TABLE],
            creates_tables: false,
            refused: false,
        },
        CatalogRow {
            case: "the other table of this Region's own Data Catalog",
            catalog: Some(catalog_arn(REGION)),
            tables: &[SECOND_TABLE],
            creates_tables: false,
            refused: false,
        },
        CatalogRow {
            case: "the Data Catalog of us-east-1",
            catalog: Some(catalog_arn("us-east-1")),
            tables: &[FIRST_TABLE],
            creates_tables: false,
            refused: true,
        },
        CatalogRow {
            case: "the Data Catalog of eu-west-1",
            catalog: Some(catalog_arn("eu-west-1")),
            tables: &[FIRST_TABLE],
            creates_tables: false,
            refused: true,
        },
        CatalogRow {
            case: "the Data Catalog of ap-southeast-2",
            catalog: Some(catalog_arn("ap-southeast-2")),
            tables: &[SECOND_TABLE],
            creates_tables: false,
            refused: true,
        },
        CatalogRow {
            case: "a catalog resource inside another Region's Data Catalog",
            catalog: Some(format!("{}/lakehouse", catalog_arn("us-east-1"))),
            tables: &[FIRST_TABLE],
            creates_tables: false,
            refused: true,
        },
        CatalogRow {
            case: "another Region's Data Catalog, with Firehose creating the tables",
            catalog: Some(catalog_arn("us-east-1")),
            tables: &[FIRST_TABLE],
            creates_tables: true,
            refused: true,
        },
        CatalogRow {
            case: "another Region's Data Catalog, addressed from a second create",
            catalog: Some(catalog_arn("us-east-1")),
            tables: &[SECOND_TABLE],
            creates_tables: true,
            refused: true,
        },
    ]
}

/// RULE: an Iceberg destination's tables are read out of the Data Catalog the configuration's
/// `CatalogARN` addresses, which is the catalog of that ARN's own Region — so a create naming a
/// catalog outside the Region serving it is refused with `InvalidArgumentException` and the
/// unreadable-table sentence, and registers no stream; one naming this Region's catalog is
/// accepted and reports the tables it named.
#[tokio::test]
async fn an_iceberg_destination_resolves_its_tables_in_the_region_its_catalog_names() {
    let emulator = catalog_with_two_tables().await;

    for (index, row) in catalog_rows().into_iter().enumerate() {
        let stream = format!("catalog-region-{index}");
        let (status, answered) = emulator
            .firehose(
                "CreateDeliveryStream",
                json!({
                    "DeliveryStreamName": stream,
                    "DeliveryStreamType": "DirectPut",
                    "IcebergDestinationConfiguration": iceberg_destination(
                        row.catalog.as_deref(),
                        row.tables,
                        row.creates_tables,
                    ),
                }),
            )
            .await;

        if !row.refused {
            assert_eq!(
                status, 200,
                "case {:?}: expected the create to be accepted, got {status} with {answered:?}",
                row.case
            );
            await_active(&emulator, row.case, &stream).await;
            let described = emulator
                .firehose_ok(
                    "DescribeDeliveryStream",
                    json!({ "DeliveryStreamName": stream }),
                )
                .await;
            let reported = reported_tables(&described);
            let expected: Vec<String> =
                row.tables.iter().map(|table| (*table).to_string()).collect();
            assert_eq!(
                reported, expected,
                "case {:?}: expected the destination to report {expected:?}, got {reported:?}",
                row.case
            );
            continue;
        }

        assert_eq!(
            status, 400,
            "case {:?}: expected the create to be refused, got {status} with {answered:?}",
            row.case
        );
        let code = error_code(&answered);
        assert_eq!(
            code, INVALID_ARGUMENT,
            "case {:?}: expected {INVALID_ARGUMENT}, got {code:?} with {answered:?}",
            row.case
        );
        let message = error_message(&answered);
        assert_eq!(
            message,
            unreadable_table(ROLE_ARN),
            "case {:?}: expected {:?}, got {message:?}",
            row.case,
            unreadable_table(ROLE_ARN)
        );

        // A refused create registers nothing under the name it asked for.
        let (status, read) = emulator
            .firehose(
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": stream }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {:?}: the refused create must leave no stream behind, got {status} with \
             {read:?}",
            row.case
        );
        let code = error_code(&read);
        assert_eq!(
            code, NOT_FOUND,
            "case {:?}: expected {NOT_FOUND} for the refused name, got {code:?} with {read:?}",
            row.case
        );
    }
}

/// The destination table names an Iceberg destination's description reports, in order.
fn reported_tables(described: &Value) -> Vec<String> {
    at(
        described,
        "DeliveryStreamDescription/Destinations",
    )
    .as_array()
    .and_then(|destinations| destinations.first())
    .map(|destination| {
        destination["IcebergDestinationDescription"]["DestinationTableConfigurationList"]
            .as_array()
            .map(|tables| {
                tables
                    .iter()
                    .map(|table| {
                        table["DestinationTableName"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default()
    })
    .unwrap_or_default()
}

/// The `VersionId` and the one destination id a stream reports.
async fn version_and_destination(emulator: &Emulator, stream: &str) -> (String, String) {
    let described = emulator
        .firehose_ok(
            "DescribeDeliveryStream",
            json!({ "DeliveryStreamName": stream }),
        )
        .await;
    let version = at(&described, "DeliveryStreamDescription/VersionId")
        .as_str()
        .unwrap_or_else(|| panic!("the description reports a VersionId, got {described:?}"))
        .to_string();
    let destination = at(&described, "DeliveryStreamDescription/Destinations")
        .as_array()
        .and_then(|destinations| destinations.first())
        .and_then(|destination| destination["DestinationId"].as_str())
        .unwrap_or_else(|| panic!("the description reports a DestinationId, got {described:?}"))
        .to_string();
    (version, destination)
}

/// Create the Iceberg stream `stream` pointing at [`FIRST_TABLE`] and wait for it to be `ACTIVE`.
async fn active_iceberg_stream(emulator: &Emulator, case: &str, stream: &str) {
    emulator
        .firehose_ok(
            "CreateDeliveryStream",
            json!({
                "DeliveryStreamName": stream,
                "DeliveryStreamType": "DirectPut",
                "IcebergDestinationConfiguration": iceberg_destination(
                    Some(&catalog_arn(REGION)),
                    &[FIRST_TABLE],
                    false,
                ),
            }),
        )
        .await;
    await_active(emulator, case, stream).await;
}

/// One corrective update: what the `IcebergDestinationUpdate` carries beyond the corrected table
/// list.
struct UpdateRow {
    case: &'static str,
    /// The tables the update repoints the destination at.
    tables: &'static [&'static str],
    /// A further member the update carries, merged over what the destination already holds.
    extra: Option<(&'static str, Value)>,
}

/// The corrective-update cases.
///
/// The rows differ along what the rule generalises over: which of the catalog's tables the
/// update repoints the destination at (the other one, and the one it already holds) and which
/// further parameter the update merges beside the list — a `BufferingHints`, the `AppendOnly`
/// flag, and nothing at all.
fn update_rows() -> Vec<UpdateRow> {
    vec![
        UpdateRow {
            case: "only the corrected table list",
            tables: &[SECOND_TABLE],
            extra: None,
        },
        UpdateRow {
            case: "the corrected table list and a BufferingHints",
            tables: &[SECOND_TABLE],
            extra: Some((
                "BufferingHints",
                json!({ "SizeInMBs": 2, "IntervalInSeconds": 60 }),
            )),
        },
        UpdateRow {
            case: "the stored table again and the AppendOnly flag",
            tables: &[FIRST_TABLE],
            extra: Some(("AppendOnly", json!(true))),
        },
    ]
}

/// RULE: an Iceberg-to-Iceberg `UpdateDestination` merges what it carries over the stored
/// configuration, answers HTTP 200 with an empty body and advances the stream's `VersionId` while
/// the stream stays `ACTIVE`; the version id guards that MERGE, so the same request sent again —
/// whose merge leaves the destination exactly as it is — is served the same empty output and
/// moves nothing, while an update at that left-behind version that would really change the
/// destination is refused with `ConcurrentModificationException`.
#[tokio::test]
async fn a_corrective_iceberg_update_is_merged_and_its_version_id_guards_the_merge() {
    let emulator = catalog_with_two_tables().await;

    for (index, row) in update_rows().into_iter().enumerate() {
        let stream = format!("iceberg-corrective-{index}");
        active_iceberg_stream(&emulator, row.case, &stream).await;
        let (version, destination) = version_and_destination(&emulator, &stream).await;

        let mut update = json!({
            "DestinationTableConfigurationList": row.tables
                .iter()
                .map(|table| json!({
                    "DestinationDatabaseName": DATABASE,
                    "DestinationTableName": table,
                }))
                .collect::<Vec<Value>>(),
        });
        if let Some((member, value)) = row.extra.clone() {
            update[member] = value;
        }
        let request = json!({
            "DeliveryStreamName": stream,
            "CurrentDeliveryStreamVersionId": version,
            "DestinationId": destination,
            "IcebergDestinationUpdate": update,
        });

        let (status, answered) = emulator.firehose("UpdateDestination", request.clone()).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the corrective update to be accepted, got {status} with \
             {answered:?}",
            row.case
        );
        assert_eq!(
            answered,
            json!({}),
            "case {:?}: expected the empty output document, got {answered:?}",
            row.case
        );

        // The merge is what the destination now reports, and the stream advanced one version
        // while staying ACTIVE.
        let described = emulator
            .firehose_ok(
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": stream }),
            )
            .await;
        let reported = reported_tables(&described);
        let expected: Vec<String> = row.tables.iter().map(|table| (*table).to_string()).collect();
        assert_eq!(
            reported, expected,
            "case {:?}: expected the destination to report {expected:?}, got {reported:?}",
            row.case
        );
        let bumped = at(&described, "DeliveryStreamDescription/VersionId")
            .as_str()
            .unwrap_or_default()
            .to_string();
        let want = next_version(&version);
        assert_eq!(
            bumped, want,
            "case {:?}: expected the VersionId to advance to {want:?}, got {bumped:?}",
            row.case
        );
        let status_now = at(&described, "DeliveryStreamDescription/DeliveryStreamStatus")
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            status_now, "ACTIVE",
            "case {:?}: expected the stream to stay ACTIVE, got {status_now:?}",
            row.case
        );
        // The Amazon S3 location the update did not carry is still the one the create wrote:
        // the parameters an update leaves out keep their values.
        let kept = at(&described, "DeliveryStreamDescription/Destinations")
            .as_array()
            .and_then(|destinations| destinations.first())
            .map(|destination| {
                destination["IcebergDestinationDescription"]["S3DestinationDescription"]
                    ["BucketARN"]
                    .clone()
            })
            .unwrap_or(Value::Null);
        assert_eq!(
            kept,
            json!(format!("arn:aws:s3:::{BUCKET}")),
            "case {:?}: expected the merge to keep the stored Amazon S3 location, got {kept:?}",
            row.case
        );

        // The SAME request again names the version the stream has left behind — and its merge
        // leaves the destination exactly as the accepted one wrote it. A merge that changes
        // nothing conflicts with nothing, so it is answered the same empty output and moves
        // neither the destination nor the version: a caller repeating an update it already
        // made is asking for the configuration that already holds.
        let (status, repeated) = emulator
            .firehose("UpdateDestination", request.clone())
            .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the repeated update to merge nothing and be served, got \
             {status} with {repeated:?}",
            row.case
        );
        assert_eq!(
            repeated,
            json!({}),
            "case {:?}: expected the empty output document, got {repeated:?}",
            row.case
        );
        let after_repeat = emulator
            .firehose_ok(
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": stream }),
            )
            .await;
        let still = at(&after_repeat, "DeliveryStreamDescription/VersionId")
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            still, want,
            "case {:?}: a repeated update mints no version, expected {want:?}, got {still:?}",
            row.case
        );
        assert_eq!(
            reported_tables(&after_repeat),
            expected,
            "case {:?}: a repeated update changes nothing, expected {expected:?}",
            row.case
        );

        // An update at that SAME left-behind version that would really change the destination
        // is the conflicting merge the version id guards against.
        let mut conflicting = request.clone();
        conflicting["IcebergDestinationUpdate"]["BufferingHints"] =
            json!({ "SizeInMBs": 9, "IntervalInSeconds": 180 });
        let (status, refused) = emulator.firehose("UpdateDestination", conflicting).await;
        assert_eq!(
            status, 400,
            "case {:?}: expected the conflicting update to be refused, got {status} with \
             {refused:?}",
            row.case
        );
        let code = error_code(&refused);
        assert_eq!(
            code, CONCURRENT_MODIFICATION,
            "case {:?}: expected {CONCURRENT_MODIFICATION}, got {code:?} with {refused:?}",
            row.case
        );
        let message = error_message(&refused);
        let stated = format!(
            "Cannot update firehose: {stream} since the current version id: {want} and \
             specified version id: {version} do not match"
        );
        assert_eq!(
            message, stated,
            "case {:?}: expected {stated:?}, got {message:?}",
            row.case
        );
        let reported = reported_tables(
            &emulator
                .firehose_ok(
                    "DescribeDeliveryStream",
                    json!({ "DeliveryStreamName": stream }),
                )
                .await,
        );
        assert_eq!(
            reported, expected,
            "case {:?}: the refused update must change nothing, expected {expected:?}, got \
             {reported:?}",
            row.case
        );
    }
}

/// The version id one accepted update advances `version` to: `DeliveryStreamVersionId` is a
/// decimal number (`@pattern ^[0-9]+$`), so the next one is the next number.
fn next_version(version: &str) -> String {
    let current: u64 = version
        .parse()
        .unwrap_or_else(|_| panic!("the reported VersionId is a decimal number, got {version:?}"));
    (current + 1).to_string()
}

/// RULE (the same catalog rule, on the UPDATE path): an `IcebergDestinationUpdate` naming a Data
/// Catalog of another Region resolves no destination table either, so it is refused with the same
/// sentence and the stored destination and the stream's `VersionId` are left as they were.
#[tokio::test]
async fn an_iceberg_update_naming_another_regions_catalog_is_refused_and_changes_nothing() {
    let emulator = catalog_with_two_tables().await;

    // The rows differ along the Region the update's catalog ARN addresses and whether it names
    // the account's Data Catalog itself or a catalog resource inside it.
    for (index, catalog) in [
        catalog_arn("us-east-1"),
        catalog_arn("eu-west-1"),
        format!("{}/lakehouse", catalog_arn("ap-southeast-2")),
    ]
    .into_iter()
    .enumerate()
    {
        let case = catalog.clone();
        let stream = format!("iceberg-update-region-{index}");
        active_iceberg_stream(&emulator, &case, &stream).await;
        let (version, destination) = version_and_destination(&emulator, &stream).await;

        let (status, refused) = emulator
            .firehose(
                "UpdateDestination",
                json!({
                    "DeliveryStreamName": stream,
                    "CurrentDeliveryStreamVersionId": version,
                    "DestinationId": destination,
                    "IcebergDestinationUpdate": {
                        "CatalogConfiguration": { "CatalogARN": catalog },
                        "DestinationTableConfigurationList": [{
                            "DestinationDatabaseName": DATABASE,
                            "DestinationTableName": SECOND_TABLE,
                        }],
                    },
                }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the update to be refused, got {status} with {refused:?}"
        );
        let code = error_code(&refused);
        assert_eq!(
            code, INVALID_ARGUMENT,
            "case {case:?}: expected {INVALID_ARGUMENT}, got {code:?} with {refused:?}"
        );
        let message = error_message(&refused);
        assert_eq!(
            message,
            unreadable_table(ROLE_ARN),
            "case {case:?}: expected {:?}, got {message:?}",
            unreadable_table(ROLE_ARN)
        );

        // Nothing of the stream moved: the destination still names the table the create wrote,
        // and the version id is the one the refused update was working from.
        let described = emulator
            .firehose_ok(
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": stream }),
            )
            .await;
        let reported = reported_tables(&described);
        assert_eq!(
            reported,
            vec![FIRST_TABLE.to_string()],
            "case {case:?}: expected the stored table to be kept, got {reported:?}"
        );
        let still = at(&described, "DeliveryStreamDescription/VersionId")
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            still, version,
            "case {case:?}: expected the VersionId to stay {version:?}, got {still:?}"
        );
    }
}
