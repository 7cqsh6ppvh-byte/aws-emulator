// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the Data Catalog's EXPORT configuration:
//! `PutDataCatalogExportConfiguration` and `GetDataCatalogExportConfiguration`.
//!
//! The rules under test:
//!
//! * The export configuration is ONE record per catalog carrying THREE exports (`Assets`,
//!   `Lineage`, `DataQuality`), each with its own `S3TablesExport` setting and its own
//!   `S3TablesExportState`. A catalog no write has configured reports every one of them off
//!   (`DISABLED`, status `DISABLED`) with no instants rather than missing an entity, and a
//!   read never changes what a later read sees.
//! * A write sets the exports it NAMES and leaves the ones it does not where they stand, and
//!   an export whose setting it changed is in that direction's transitional status
//!   (`ENABLING`/`DISABLING`) until the clock reaches the due instant the write stored. The
//!   data quality export has no `ENABLING` state — "data quality results are exported as they
//!   are produced" — so it is settled at once. The due instant is stored, so nothing sleeps
//!   for the span.
//! * The metadata is exported into ONE table bucket per account and Region, which S3 TABLES
//!   owns: leaving any export on brings that bucket into existence there, the read names it
//!   only while that service holds it, and a write naming an encryption the bucket already
//!   there does not use is refused with `ConflictException` (HTTP 400) — the bucket's
//!   encryption is the bucket's own.
//! * A retry carrying the `ClientToken` of the write already stored is that write, not a
//!   second one.
//!
//! Each suite is a TABLE whose rows differ along what the rule generalises over: which of the
//! three exports a write names, which published `ExportSetting` it asks for, which published
//! `SseAlgorithm` it names and whether a key comes with it, which side of the due instant the
//! read lands on, how the bucket already there came to exist, and whether a client token is
//! carried.
//!
//! Every Glue call goes over the wire through the shared [`crate::wire`] harness, and every
//! S3 Tables call over that service's own restJson1 route, so what is asserted is HTTP
//! behaviour and not a direct call into a handler.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Map, Value};
use service_com_amazonaws_glue_awsglue::state::{
    ComAmazonawsGlueAwsglueState, EXPORT_CONFIGURATION_SETTLES_AFTER, EXPORT_TABLE_BUCKET_NAME,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, error_code, error_message, ok, ACCOUNT_ID, REGION};

/// The published values of the modelled `ExportSetting` enum, which are the only values the
/// `S3TablesExport` member of each export accepts.
///
/// Source: `smithy_query(query="shape", shape="ExportSetting")` on this crate's model, whose
/// `values` are exactly these two.
const PUBLISHED_EXPORT_SETTINGS: [&str; 2] = ["ENABLED", "DISABLED"];

/// The published values of the modelled `ExportStatus` enum: the statuses an export's state
/// may report.
///
/// Source: `smithy_query(query="shape", shape="ExportStatus")`.
const PUBLISHED_EXPORT_STATUSES: [&str; 5] =
    ["ENABLING", "ENABLED", "DISABLING", "DISABLED", "FAILED"];

/// The three exports one configuration carries, under the member each is written and read
/// through.
///
/// Source: the member list of `PutDataCatalogExportConfigurationInput` and of
/// `GetDataCatalogExportConfigurationOutput` (`smithy_query(query="operation",
/// operation="PutDataCatalogExportConfiguration,GetDataCatalogExportConfiguration")`).
const EXPORTS: [&str; 3] = ["Assets", "Lineage", "DataQuality"];

/// The server-side encryption algorithms an export configuration may name.
///
/// Source: the documentation of `ExportEncryptionConfiguration$SseAlgorithm` — "Valid values
/// are `AES256` and `aws:kms`".
const PUBLISHED_SSE_ALGORITHMS: [&str; 2] = ["AES256", "aws:kms"];

/// Two KMS key ARNs of the form the modelled `ExportEncryptionConfiguration$KmsKeyArn`
/// pattern accepts (`^arn:aws[-a-z0-9]*:kms:[-a-z0-9]*:[0-9]{12}:key/.+$`), differing in key
/// id so a key a refusal or a read turns on cannot be a constant.
const KMS_KEY_ARN: &str =
    "arn:aws:kms:us-east-1:000000000000:key/1234abcd-12ab-34cd-56ef-1234567890ab";
const OTHER_KMS_KEY_ARN: &str =
    "arn:aws:kms:us-east-1:000000000000:key/fedcba98-7654-3210-fedc-ba9876543210";

/// The whole `Message` a write disagreeing with the table bucket already there is refused
/// with — written out here rather than read from the crate's own builder, so this suite pins
/// the wording and the JSON document it travels in.
const BUCKET_ENCRYPTION_CONFLICT: &str = "{\"Message\":\"The existing table bucket aws-catalog \
                                          uses a different encryption configuration than the \
                                          request.\"}";

/// An emulator with Glue AND S3 Tables mounted on one shared engine, plus that engine: the
/// table bucket the export writes into is an S3 Tables resource, so that service has to be
/// mounted for the account to hold one.
fn emulator_with_s3_tables() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_glue_awsglue::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_s3tables_s3tablebuckets::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, engine)
}

/// The ARN S3 Tables holds a table bucket of `name` under, in [`REGION`].
fn bucket_arn(name: &str) -> String {
    format!("arn:aws:s3tables:{REGION}:{ACCOUNT_ID}:bucket/{name}")
}

/// An `@httpLabel` is ONE path segment, so an ARN's `:` and `/` travel percent-encoded or the
/// request addresses a different route.
fn encode(value: &str) -> String {
    value.replace(':', "%3A").replace('/', "%2F")
}

/// Make one restJson1 call to the S3 TABLES service mounted beside Glue, and return its HTTP
/// status and parsed body. The credential scope names that service's signing name, which is
/// what routes the request to it.
async fn s3tables_call(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Vec::new, |value| value.to_string().into_bytes());
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential=AKIDGLUETEST/20260101/{REGION}/s3tables/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=0000"
    );
    let request = smithy_server_runtime::http::Request::builder()
        .method(method)
        .uri(format!("https://s3tables.{REGION}.amazonaws.com{path}"))
        .header("authorization", authorization)
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("build the request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// `CreateTableBucket` through S3 Tables' own API: how a CALLER puts a table bucket of `name`
/// in the account, under `encryption` when it names one.
async fn create_table_bucket(
    router: &MultiServiceRouter,
    name: &str,
    encryption: Option<&Value>,
) -> (u16, Value) {
    let mut request = Map::new();
    request.insert("name".to_string(), json!(name));
    if let Some(encryption) = encryption {
        request.insert("encryptionConfiguration".to_string(), encryption.clone());
    }
    s3tables_call(router, "PUT", "/buckets", Some(&Value::Object(request))).await
}

/// `GetTableBucket` through S3 Tables' own API: the read that says whether that service holds
/// the bucket `arn` names.
async fn get_table_bucket(router: &MultiServiceRouter, arn: &str) -> (u16, Value) {
    s3tables_call(router, "GET", &format!("/buckets/{}", encode(arn)), None).await
}

/// `GetTableBucketEncryption` through S3 Tables' own API.
async fn get_table_bucket_encryption(router: &MultiServiceRouter, arn: &str) -> (u16, Value) {
    s3tables_call(
        router,
        "GET",
        &format!("/buckets/{}/encryption", encode(arn)),
        None,
    )
    .await
}

/// The `PutDataCatalogExportConfiguration` body for one row: the setting each export the row
/// names is asked for, and the encryption configuration and client token where it carries
/// them.
fn put_body(
    exports: &[(&str, &str)],
    encryption: Option<&Value>,
    client_token: Option<&str>,
) -> Value {
    let mut request = Map::new();
    for (export, setting) in exports {
        request.insert(
            (*export).to_string(),
            json!({ "S3TablesExport": setting }),
        );
    }
    if let Some(encryption) = encryption {
        request.insert(
            "S3TablesConfiguration".to_string(),
            json!({ "EncryptionConfiguration": encryption.clone() }),
        );
    }
    if let Some(token) = client_token {
        request.insert("ClientToken".to_string(), json!(token));
    }
    Value::Object(request)
}

/// An `ExportEncryptionConfiguration` naming `algorithm`, and `key` where there is one.
fn encryption(algorithm: &str, key: Option<&str>) -> Value {
    let mut configuration = Map::new();
    configuration.insert("SseAlgorithm".to_string(), json!(algorithm));
    if let Some(key) = key {
        configuration.insert("KmsKeyArn".to_string(), json!(key));
    }
    Value::Object(configuration)
}

/// The export configuration a read reports.
async fn get_configuration(router: &MultiServiceRouter) -> Value {
    ok(router, "GetDataCatalogExportConfiguration", &json!({})).await
}

/// The `S3TablesExport` setting a document reports for one export.
fn setting_of(document: &Value, export: &str) -> Value {
    document[export]["S3TablesExport"].clone()
}

/// The `S3TablesExportState$Status` a read reports for one export.
fn status_of(document: &Value, export: &str) -> Value {
    document[export]["S3TablesExportState"]["Status"].clone()
}

/// Pull the stored configuration's instants back by `elapsed`, so a suite can observe the
/// status the clock owes it without sleeping for the span.
///
/// Shared with `tests/all/data_catalog_export_reported_members.rs`, which drives the same
/// clock over the members a read reports per export family.
pub fn rewind(engine: &Arc<engine::InMemoryEngine>, elapsed: Duration) {
    let state = engine.state::<ComAmazonawsGlueAwsglueState>();
    let mut store = state.lock();
    let configuration = store
        .catalogs
        .get_mut(ACCOUNT_ID)
        .and_then(|catalog| catalog.export_configuration.as_mut())
        .expect("the catalog holds an export configuration");
    let back = |at: SystemTime| at.checked_sub(elapsed).expect("an instant in range");
    configuration.created_at = back(configuration.created_at);
    configuration.updated_at = back(configuration.updated_at);
    configuration.assets.settled_at = back(configuration.assets.settled_at);
    configuration.lineage.settled_at = back(configuration.lineage.settled_at);
    configuration.data_quality.settled_at = back(configuration.data_quality.settled_at);
}

/// A catalog no write has configured reports every export as off, and the read reports rather
/// than writes: repeated reads answer the same thing and leave the next read alone.
#[tokio::test]
async fn an_unconfigured_catalog_reports_every_export_as_off() {
    let (router, _engine) = emulator_with_s3_tables();

    for case in ["the first read", "a second read"] {
        let read = get_configuration(&router).await;
        for export in EXPORTS {
            assert_eq!(
                setting_of(&read, export),
                json!("DISABLED"),
                "case {case}: {export} must report S3TablesExport DISABLED, got {read}"
            );
            assert_eq!(
                status_of(&read, export),
                json!("DISABLED"),
                "case {case}: {export} must report status DISABLED, got {read}"
            );
        }
        // No write has stamped the configuration, so there is no instant to report.
        for member in ["CreatedAt", "UpdatedAt"] {
            assert_eq!(
                read.get(member),
                None,
                "case {case}: an unconfigured catalog reports no {member}, got {read}"
            );
        }
        // The bucket the exports write into belongs to S3 Tables, which holds none yet.
        assert_eq!(
            read["S3TablesConfiguration"].get("TableBucketArn"),
            None,
            "case {case}: no table bucket is reported before one exists, got {read}"
        );
    }
}

/// One row of the write-and-read table: the exports a write names, and what every export is
/// set to afterwards.
struct RoundTrip {
    case: &'static str,
    /// The `(export, setting)` pairs the write carries.
    written: Vec<(&'static str, &'static str)>,
    /// `(Assets, Lineage, DataQuality)` as the read must report them after the write.
    expected: (&'static str, &'static str, &'static str),
}

/// The rows: they differ along WHICH of the three exports a write names and WHICH published
/// setting it asks for, which is what the rule generalises over.
fn round_trip_rows() -> Vec<RoundTrip> {
    vec![
        RoundTrip {
            case: "only the asset metadata export is turned on",
            written: vec![("Assets", "ENABLED")],
            expected: ("ENABLED", "DISABLED", "DISABLED"),
        },
        RoundTrip {
            case: "only the lineage export is turned on",
            written: vec![("Lineage", "ENABLED")],
            expected: ("DISABLED", "ENABLED", "DISABLED"),
        },
        RoundTrip {
            case: "only the data quality export is turned on",
            written: vec![("DataQuality", "ENABLED")],
            expected: ("DISABLED", "DISABLED", "ENABLED"),
        },
        RoundTrip {
            case: "all three exports are turned on at once",
            written: vec![
                ("Assets", "ENABLED"),
                ("Lineage", "ENABLED"),
                ("DataQuality", "ENABLED"),
            ],
            expected: ("ENABLED", "ENABLED", "ENABLED"),
        },
        RoundTrip {
            case: "one export is asked for and another asked off in the same write",
            written: vec![("Assets", "ENABLED"), ("Lineage", "DISABLED")],
            expected: ("ENABLED", "DISABLED", "DISABLED"),
        },
        RoundTrip {
            case: "a write that asks for nothing at all leaves every export off",
            written: Vec::new(),
            expected: ("DISABLED", "DISABLED", "DISABLED"),
        },
    ]
}

/// RULE: a write stores the setting each export it names asks for, the write reports the
/// three settings back, and a later read reports the same three.
#[tokio::test]
async fn a_written_export_configuration_is_reported_back_by_the_read() {
    for row in round_trip_rows() {
        let (router, _engine) = emulator_with_s3_tables();
        let case = row.case;

        let written = ok(
            &router,
            "PutDataCatalogExportConfiguration",
            &put_body(&row.written, None, None),
        )
        .await;
        let read = get_configuration(&router).await;
        let (assets, lineage, data_quality) = row.expected;

        for (export, expected) in EXPORTS.iter().zip([assets, lineage, data_quality]) {
            assert_eq!(
                setting_of(&written, export),
                json!(expected),
                "case {case}: the write must report {export} as {expected}, got {written}"
            );
            assert_eq!(
                setting_of(&read, export),
                json!(expected),
                "case {case}: the read must report {export} as {expected}, got {read}"
            );
            assert!(
                PUBLISHED_EXPORT_STATUSES.contains(
                    &status_of(&read, export)
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                        .as_str()
                ),
                "case {case}: {export} must report one of the published statuses, got {read}"
            );
        }
        // The write stamped the record, so both instants are reported from it.
        for member in ["CreatedAt", "UpdatedAt"] {
            assert!(
                read.get(member).and_then(Value::as_f64).is_some(),
                "case {case}: the read must report {member} after a write, got {read}"
            );
        }
    }
}

/// The table above spans every published `ExportSetting`, so no value of the enum is left
/// untested by it.
#[tokio::test]
async fn the_table_spans_every_published_export_setting() {
    for setting in PUBLISHED_EXPORT_SETTINGS {
        let covered = round_trip_rows().into_iter().any(|row| {
            let (assets, lineage, data_quality) = row.expected;
            [assets, lineage, data_quality].contains(&setting)
        });
        assert!(
            covered,
            "case {setting:?}: the round-trip table must cover every published ExportSetting"
        );
    }
    // And every export is named by at least one row, so none of the three is untested.
    for export in EXPORTS {
        let covered = round_trip_rows()
            .into_iter()
            .any(|row| row.written.iter().any(|(named, _)| *named == export));
        assert!(
            covered,
            "case {export:?}: the round-trip table must name every export"
        );
    }
}

/// RULE: a write sets the exports it NAMES and leaves the others where they stand — the
/// members are optional, so a write that names one export says nothing about the other two.
#[tokio::test]
async fn an_export_a_write_does_not_name_is_left_as_it_stands() {
    let (router, _engine) = emulator_with_s3_tables();

    ok(
        &router,
        "PutDataCatalogExportConfiguration",
        &put_body(&[("Assets", "ENABLED")], None, None),
    )
    .await;
    // A second write naming only the lineage export must not take the asset export off.
    let written = ok(
        &router,
        "PutDataCatalogExportConfiguration",
        &put_body(&[("Lineage", "ENABLED")], None, None),
    )
    .await;
    assert_eq!(
        setting_of(&written, "Assets"),
        json!("ENABLED"),
        "the write must report the asset export as it stands, got {written}"
    );

    let read = get_configuration(&router).await;
    for (export, expected) in [
        ("Assets", "ENABLED"),
        ("Lineage", "ENABLED"),
        ("DataQuality", "DISABLED"),
    ] {
        assert_eq!(
            setting_of(&read, export),
            json!(expected),
            "case {export}: expected {expected} after the second write, got {read}"
        );
    }
}

/// RULE: an export whose setting a write CHANGED is in that direction's transitional status
/// until the clock reaches the due instant the write stored, and in the settled one from it.
/// The data quality export has no `ENABLING` state, so it is settled at once.
#[tokio::test]
async fn the_transitional_status_settles_when_the_clock_reaches_the_due_instant() {
    let (router, engine) = emulator_with_s3_tables();

    ok(
        &router,
        "PutDataCatalogExportConfiguration",
        &put_body(
            &[
                ("Assets", "ENABLED"),
                ("Lineage", "ENABLED"),
                ("DataQuality", "ENABLED"),
            ],
            None,
            None,
        ),
    )
    .await;

    // Straight after the write: the two exports that have to be set up are still ENABLING,
    // and the data quality one — exported as results are produced — is already ENABLED.
    let read = get_configuration(&router).await;
    for (export, expected) in [
        ("Assets", "ENABLING"),
        ("Lineage", "ENABLING"),
        ("DataQuality", "ENABLED"),
    ] {
        assert_eq!(
            status_of(&read, export),
            json!(expected),
            "case {export} before the due instant: expected {expected}, got {read}"
        );
    }

    // Past the due instant the clock owes every export its settled status.
    rewind(&engine, EXPORT_CONFIGURATION_SETTLES_AFTER);
    let settled = get_configuration(&router).await;
    for export in EXPORTS {
        assert_eq!(
            status_of(&settled, export),
            json!("ENABLED"),
            "case {export} after the due instant: expected ENABLED, got {settled}"
        );
    }

    // Turning one off re-arms the transition in the other direction.
    ok(
        &router,
        "PutDataCatalogExportConfiguration",
        &put_body(&[("Assets", "DISABLED")], None, None),
    )
    .await;
    let disabling = get_configuration(&router).await;
    assert_eq!(
        status_of(&disabling, "Assets"),
        json!("DISABLING"),
        "a setting taken off must report DISABLING until it settles, got {disabling}"
    );
    rewind(&engine, EXPORT_CONFIGURATION_SETTLES_AFTER);
    let off = get_configuration(&router).await;
    assert_eq!(
        status_of(&off, "Assets"),
        json!("DISABLED"),
        "a settled export that was taken off must report DISABLED, got {off}"
    );
}

/// One row of the bucket table: the case, the exports the write names, and whether the table
/// bucket must exist afterwards.
type BucketRow<'a> = (&'a str, &'a [(&'a str, &'a str)], bool);

/// RULE: the exports write into ONE table bucket per account and Region, which S3 Tables
/// owns: a configuration that leaves any export on brings that bucket into existence there,
/// under the encryption the write asked for, and the read names the bucket only while that
/// service holds it.
#[tokio::test]
async fn enabling_an_export_creates_the_table_bucket_in_the_service_that_owns_it() {
    // (case, the exports the write names, whether the bucket must exist afterwards)
    let rows: [BucketRow<'_>; 4] = [
        (
            "the asset metadata export is turned on",
            &[("Assets", "ENABLED")],
            true,
        ),
        (
            "the data quality export is turned on",
            &[("DataQuality", "ENABLED")],
            true,
        ),
        (
            "every export is asked off",
            &[("Assets", "DISABLED"), ("Lineage", "DISABLED")],
            false,
        ),
        ("the write names no export at all", &[], false),
    ];

    for (case, exports, expected) in rows {
        let (router, _engine) = emulator_with_s3_tables();
        let arn = bucket_arn(EXPORT_TABLE_BUCKET_NAME);

        ok(
            &router,
            "PutDataCatalogExportConfiguration",
            &put_body(exports, None, None),
        )
        .await;

        let (status, bucket) = get_table_bucket(&router, &arn).await;
        assert_eq!(
            status == 200,
            expected,
            "case {case}: expected the table bucket to exist: {expected}, got HTTP {status} \
             with {bucket}"
        );

        let read = get_configuration(&router).await;
        let reported = read["S3TablesConfiguration"]
            .get("TableBucketArn")
            .and_then(Value::as_str)
            .map(str::to_string);
        assert_eq!(
            reported,
            expected.then(|| arn.clone()),
            "case {case}: the read must name the bucket exactly while S3 Tables holds it, \
             got {read}"
        );
    }
}

/// RULE: the encryption the write asks for is the encryption the bucket is CREATED with, and
/// the read reports what the configuration asked for.
#[tokio::test]
async fn the_bucket_is_created_under_the_encryption_the_write_asked_for() {
    for algorithm in PUBLISHED_SSE_ALGORITHMS {
        let key = (algorithm == "aws:kms").then_some(KMS_KEY_ARN);
        let (router, _engine) = emulator_with_s3_tables();
        let arn = bucket_arn(EXPORT_TABLE_BUCKET_NAME);

        let written = ok(
            &router,
            "PutDataCatalogExportConfiguration",
            &put_body(
                &[("Assets", "ENABLED")],
                Some(&encryption(algorithm, key)),
                None,
            ),
        )
        .await;
        assert_eq!(
            written["S3TablesConfiguration"]["EncryptionConfiguration"]["SseAlgorithm"],
            json!(algorithm),
            "case {algorithm}: the write must report the encryption it stored, got {written}"
        );

        let (status, reported) = get_table_bucket_encryption(&router, &arn).await;
        assert_eq!(
            status, 200,
            "case {algorithm}: S3 Tables must answer for the bucket's encryption, got \
             HTTP {status} with {reported}"
        );
        assert_eq!(
            reported["encryptionConfiguration"]["sseAlgorithm"],
            json!(algorithm),
            "case {algorithm}: the bucket must carry the algorithm the write asked for, got \
             {reported}"
        );

        let read = get_configuration(&router).await;
        assert_eq!(
            read["S3TablesConfiguration"]["EncryptionConfiguration"]["SseAlgorithm"],
            json!(algorithm),
            "case {algorithm}: the read must report the stored encryption, got {read}"
        );
    }
}

/// RULE: the table bucket's encryption is the BUCKET's own, so a write naming an encryption
/// the bucket already there does not use is refused with the modelled `ConflictException`
/// (HTTP 400) and changes nothing.
#[tokio::test]
async fn a_write_disagreeing_with_the_existing_table_bucket_is_refused() {
    // (case, the encryption the bucket was created with, the one the write names)
    let rows: [(&str, Option<Value>, Value); 3] = [
        (
            "a different algorithm than the bucket's",
            Some(encryption("AES256", None)),
            encryption("aws:kms", Some(KMS_KEY_ARN)),
        ),
        (
            "the bucket's algorithm but another key",
            Some(encryption("aws:kms", Some(KMS_KEY_ARN))),
            encryption("aws:kms", Some(OTHER_KMS_KEY_ARN)),
        ),
        (
            "a key where the bucket is encrypted by the service's default",
            None,
            encryption("aws:kms", Some(KMS_KEY_ARN)),
        ),
    ];

    for (case, bucket_encryption, requested) in rows {
        let (router, _engine) = emulator_with_s3_tables();
        // The bucket is put there by a CALLER of the service that owns it, so what the
        // refusal is decided against is that service's own record.
        let bucket_body = bucket_encryption.map(|encryption| {
            json!({
                "sseAlgorithm": encryption["SseAlgorithm"],
                "kmsKeyArn": encryption.get("KmsKeyArn").cloned().unwrap_or(Value::Null),
            })
        });
        let staged = bucket_body.as_ref().map(|body| {
            let mut compacted = Map::new();
            for (key, value) in body.as_object().expect("an object") {
                if !value.is_null() {
                    compacted.insert(key.clone(), value.clone());
                }
            }
            Value::Object(compacted)
        });
        let (status, created) =
            create_table_bucket(&router, EXPORT_TABLE_BUCKET_NAME, staged.as_ref()).await;
        assert_eq!(
            status, 200,
            "case {case}: the staged bucket must be created, got HTTP {status} with {created}"
        );

        let (status, refused) = call(
            &router,
            "PutDataCatalogExportConfiguration",
            &put_body(&[("Assets", "ENABLED")], Some(&requested), None),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case}: a disagreeing write must be refused with HTTP 400, got {status} \
             with {refused}"
        );
        assert!(
            error_code(&refused).ends_with("ConflictException"),
            "case {case}: expected ConflictException, got {}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            BUCKET_ENCRYPTION_CONFLICT,
            "case {case}: expected the bucket conflict wording, got {}",
            error_message(&refused)
        );

        // Refused, so nothing was stored: every export is still off.
        let read = get_configuration(&router).await;
        for export in EXPORTS {
            assert_eq!(
                setting_of(&read, export),
                json!("DISABLED"),
                "case {case}: a refused write must store nothing, got {read}"
            );
        }
    }
}

/// RULE: a retry carrying the `ClientToken` of the write already stored is that write — it is
/// answered with the configuration that write stored and changes nothing.
#[tokio::test]
async fn a_retry_under_the_stored_client_token_is_the_write_it_retries() {
    let (router, _engine) = emulator_with_s3_tables();

    let first = ok(
        &router,
        "PutDataCatalogExportConfiguration",
        &put_body(&[("Assets", "ENABLED")], None, Some("the-first-write")),
    )
    .await;

    // The retry asks for something else under the SAME token, so what it answers says
    // whether the token was honoured.
    let retry = ok(
        &router,
        "PutDataCatalogExportConfiguration",
        &put_body(&[("Assets", "DISABLED")], None, Some("the-first-write")),
    )
    .await;
    assert_eq!(
        setting_of(&retry, "Assets"),
        setting_of(&first, "Assets"),
        "the retry must answer with the write it retries, got {retry}"
    );

    let read = get_configuration(&router).await;
    assert_eq!(
        setting_of(&read, "Assets"),
        json!("ENABLED"),
        "the retry must change nothing, got {read}"
    );

    // A write under ANOTHER token is a second write and is applied.
    ok(
        &router,
        "PutDataCatalogExportConfiguration",
        &put_body(&[("Assets", "DISABLED")], None, Some("the-second-write")),
    )
    .await;
    let after = get_configuration(&router).await;
    assert_eq!(
        setting_of(&after, "Assets"),
        json!("DISABLED"),
        "a write under another token must be applied, got {after}"
    );
}

/// RULE: `SseAlgorithm` is a plain string the request walk admits any value for, so a value
/// outside the documented pair is refused by the write with the modelled
/// `InvalidInputException` (HTTP 400) rather than stored.
#[tokio::test]
async fn an_sse_algorithm_outside_the_published_pair_is_refused() {
    let (router, _engine) = emulator_with_s3_tables();

    for algorithm in ["AES128", "aes256", "none", ""] {
        let (status, refused) = call(
            &router,
            "PutDataCatalogExportConfiguration",
            &put_body(
                &[("Assets", "ENABLED")],
                Some(&encryption(algorithm, None)),
                None,
            ),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {algorithm:?}: expected HTTP 400, got {status} with {refused}"
        );
        assert!(
            error_code(&refused).ends_with("InvalidInputException"),
            "case {algorithm:?}: expected InvalidInputException, got {}",
            error_code(&refused)
        );
        assert!(
            error_message(&refused).contains(algorithm) || algorithm.is_empty(),
            "case {algorithm:?}: the refusal must name the algorithm sent, got {}",
            error_message(&refused)
        );
    }

    // Nothing was stored by any of them.
    let read = get_configuration(&router).await;
    for export in EXPORTS {
        assert_eq!(
            setting_of(&read, export),
            json!("DISABLED"),
            "a refused write must store nothing, got {read}"
        );
    }
}
