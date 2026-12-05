// SPDX-License-Identifier: CC0-1.0

//! The refusals the service's DATA endpoint words in its own way, pinned over a
//! SET of inputs rather than over the one request a recording happened to carry.
//!
//! The model hosts this service on three endpoints (`smithy_query(query="operation",
//! …)`, member `endpoint.hostPrefix`) — `api.`, the control plane that holds the
//! asset models and the assets, `monitor.`, the Monitor plane, and `data.`, the
//! time-series plane that reads and writes their values — and the data plane does
//! not word a refusal the way the other two do. The three rules below are the data
//! endpoint's, each driven over every operation of that endpoint it reaches:
//!
//! 1. an `(assetId, propertyId)` pair is resolved as ONE property lookup, so a
//!    pair that names no property — whichever half is the missing one — is the
//!    modelled 404 stating a PROPERTY that was not found and naming both ids,
//!    never a missing asset;
//! 2. a CSV file format a bulk import states must describe a usable row (an
//!    identifier, the data type, the timestamp and the value), while a list that
//!    does describe one is served — a bulk import is held to no precondition on
//!    the account's own storage;
//! 3. a constraint-violation report of this endpoint QUOTES the value it rejected
//!    and quotes a member's expression without the pair of anchors the model wraps
//!    it in — where the control plane's report states neither, which the rows here
//!    contrast against;
//! 4. an aggregate answer is bounded by the SAMPLES the store holds for the stream
//!    rather than by the width of the range the request names: a window is
//!    materialised only where a sample falls in it;
//! 5. the two property-identification mistakes are TWO sentences — naming the
//!    alias beside both ids, and naming no complete form at all — and every
//!    single-property read of this endpoint states the same two;
//! 6. a window that does not OPEN before it CLOSES names no range at all, so
//!    every read of this endpoint that takes one refuses it, in one sentence.
//!
//! Every expected string is written out BY HAND as an independent oracle: this
//! suite calls no message helper of the crate. Everything is driven over HTTP
//! through the same `MultiServiceRouter` the emulator boots with, so each
//! assertion is about the wire behaviour a client sees.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::asset_lifecycle::{call, error_code, router};
use crate::hierarchies_etags_and_refusals::{create_asset, create_model, error_message};
use crate::storage_configuration::put as put_storage;
use crate::support::now_seconds;

/// A well-formed `ID` UUID nothing in this suite is stored under.
const UNKNOWN_ID: &str = "cccccccc-dddd-4eee-8fff-aaaaaaaaaaaa";

/// A second one, so a request can be wrong in both halves of the pair at once.
const OTHER_UNKNOWN_ID: &str = "33333333-4444-4555-8666-777777777777";

/// The code this service answers a request that broke one of the model's own
/// rules with ("The request isn't valid …" —
/// `smithy_query(query="operation", operation="CreateBulkImportJob")`).
const INVALID_REQUEST: &str = "InvalidRequestException";

/// The code an absent resource is answered with.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The `@httpQuery`-bound window the aggregate reader requires, as the ISO-8601
/// `date-time` form a query parameter carries it in.
const WINDOW: &str = "startDate=2026-01-01T00:00:00Z&endDate=2026-01-02T00:00:00Z";

/// The sentence a CSV column list that describes no usable row is refused with,
/// written out by hand from the service's own wording (its grammatical defect
/// included). It carries no variable part.
const CSV_REFUSAL: &str = "Provided CSV file format contains must contain an identifier, \
                           data type, timestamp, and value";

/// The `jobRoleArn` every create below names: an ARN of the form the modelled
/// `ARN` pattern admits.
const JOB_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/SiteWiseBulkImport";

/// The sentence the data endpoint reports an unresolvable `(assetId, propertyId)`
/// pair with: the pair is one property lookup, so both ids are named and the
/// property is what was not found.
fn property_absence(asset_id: &str, property_id: &str) -> String {
    format!("Property not found (Property Id = {property_id}, Asset Id = {asset_id})")
}

/// One clause of a constraint report as the DATA endpoint states it: the value it
/// rejected, the member and the requirement.
fn data_clause(value: &str, member: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{member}' failed to satisfy constraint: {requirement}")
}

/// The requirement an expression states, over the expression as the endpoint
/// quotes it.
fn must_match(expression: &str) -> String {
    format!("Member must satisfy regular expression pattern: {expression}")
}

/// The whole report: the envelope counts the clauses and joins them with `; `.
fn report(clauses: &[String]) -> String {
    match clauses {
        [one] => format!("1 validation error detected: {one}"),
        many => format!(
            "{} validation errors detected: {}",
            many.len(),
            many.join("; ")
        ),
    }
}

/// An asset of a model carrying one measurement, and the id of that materialised
/// property: a pair whose halves both resolve, so a row can be wrong in exactly
/// one of them.
async fn fixture(router: &MultiServiceRouter, name: &str) -> (String, String) {
    let model_id = create_model(
        router,
        json!({
            "assetModelName": format!("{name} model"),
            "assetModelProperties": [
                {"name": "Temperature", "dataType": "DOUBLE", "type": {"measurement": {}}}
            ]
        }),
    )
    .await;
    let asset_id = create_asset(
        router,
        json!({ "assetName": name, "assetModelId": model_id }),
    )
    .await;
    let (status, described) = call(router, "GET", &format!("/assets/{asset_id}"), None).await;
    assert_eq!(status, 200, "DescribeAsset {name}: got {status} {described}");
    let property_id = described["assetProperties"][0]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("no materialised property in {described}"))
        .to_string();
    (asset_id, property_id)
}

/// Every single-read of the data endpoint that addresses a property by the pair,
/// as the URI each takes for one.
fn pair_reads(asset_id: &str, property_id: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            "GetAssetPropertyValue",
            format!("/properties/latest?assetId={asset_id}&propertyId={property_id}"),
        ),
        (
            "GetAssetPropertyValueHistory",
            format!("/properties/history?assetId={asset_id}&propertyId={property_id}"),
        ),
        (
            "GetAssetPropertyAggregates",
            format!(
                "/properties/aggregates?assetId={asset_id}&propertyId={property_id}\
                 &aggregateTypes=COUNT&resolution=1m&{WINDOW}"
            ),
        ),
        (
            "GetInterpolatedAssetPropertyValues",
            format!(
                "/properties/interpolated?assetId={asset_id}&propertyId={property_id}\
                 &startTimeInSeconds=1000&endTimeInSeconds=1100&intervalInSeconds=10\
                 &quality=GOOD&type=LINEAR_INTERPOLATION"
            ),
        ),
    ]
}

/// Rule 1 over the SINGLE reads: the rows vary along which half of the pair fails
/// to resolve — neither, the asset alone, the property alone, and a property that
/// exists on ANOTHER asset — and the expected message is built from the row's own
/// ids, so no row can pass by matching a hard-coded one.
#[tokio::test]
async fn a_pair_that_names_no_property_is_one_property_lookup_failure() {
    let router = router();
    let (asset_id, property_id) = fixture(&router, "Turbine1").await;
    let (other_asset, other_property) = fixture(&router, "Turbine2").await;

    let pairs: Vec<(&str, String, String)> = vec![
        (
            "both halves absent",
            UNKNOWN_ID.to_string(),
            OTHER_UNKNOWN_ID.to_string(),
        ),
        (
            "an absent asset carrying a property id that exists elsewhere",
            UNKNOWN_ID.to_string(),
            property_id.clone(),
        ),
        (
            "an asset that exists and a property id nothing minted",
            asset_id.clone(),
            UNKNOWN_ID.to_string(),
        ),
        (
            "an asset that exists and another asset's property",
            asset_id.clone(),
            other_property.clone(),
        ),
        (
            "the other asset and this asset's property",
            other_asset.clone(),
            property_id.clone(),
        ),
    ];

    for (variation, asset, property) in &pairs {
        for (operation, uri) in pair_reads(asset, property) {
            let case = format!("{operation}, {variation}");
            let (status, answered) = call(&router, "GET", &uri, None).await;
            assert_eq!(
                status, 404,
                "case {case:?}: a pair naming no property is a 404, got {status} {answered}"
            );
            assert_eq!(
                error_code(&answered),
                NOT_FOUND,
                "case {case:?}: expected {NOT_FOUND}, got {answered}"
            );
            let expected = property_absence(asset, property);
            assert_eq!(
                error_message(&answered),
                expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                error_message(&answered)
            );
        }
    }

    // The pair whose halves both resolve is ANSWERED by each of those reads, so
    // the rows above are about resolution and not about the operations.
    for (operation, uri) in pair_reads(&asset_id, &property_id) {
        let (status, answered) = call(&router, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "{operation}: a pair that resolves must be answered, got {status} {answered}"
        );
    }
}

/// Rule 1 over the BATCH operations of the same endpoint, whose refusal is
/// reported per entry: the three batch reads and the batch write word the absence
/// exactly as the single reads do.
#[tokio::test]
async fn every_batch_entry_words_an_unresolvable_pair_the_same_way() {
    let router = router();
    let (asset_id, property_id) = fixture(&router, "Turbine1").await;

    // (case, the assetId, the propertyId) — the same variations the single reads
    // are driven over.
    let pairs: Vec<(&str, String, String)> = vec![
        (
            "both halves absent",
            UNKNOWN_ID.to_string(),
            OTHER_UNKNOWN_ID.to_string(),
        ),
        (
            "an asset that exists and a property id nothing minted",
            asset_id.clone(),
            UNKNOWN_ID.to_string(),
        ),
    ];

    for (variation, asset, property) in &pairs {
        // Each operation's entry for that pair, under the URI the model binds, and
        // where in the answer the refusal of one entry is reported: the batch
        // WRITE nests a refusal per timestamp inside its entry, the batch reads
        // report one per entry.
        let entries: Vec<(&str, &str, Value, bool)> = vec![
            (
                "BatchGetAssetPropertyValue",
                "/properties/batch/latest",
                json!({ "entryId": "e1", "assetId": asset, "propertyId": property }),
                false,
            ),
            (
                "BatchGetAssetPropertyValueHistory",
                "/properties/batch/history",
                json!({ "entryId": "e1", "assetId": asset, "propertyId": property }),
                false,
            ),
            (
                "BatchGetAssetPropertyAggregates",
                "/properties/batch/aggregates",
                json!({
                    "entryId": "e1",
                    "assetId": asset,
                    "propertyId": property,
                    "aggregateTypes": ["COUNT"],
                    "resolution": "1m",
                    "startDate": 1_767_225_600_i64,
                    "endDate": 1_767_312_000_i64,
                }),
                false,
            ),
            (
                "BatchPutAssetPropertyValue",
                "/properties",
                json!({
                    "entryId": "e1",
                    "assetId": asset,
                    "propertyId": property,
                    "propertyValues": [{
                        "value": { "doubleValue": 72.5 },
                        "timestamp": { "timeInSeconds": now_seconds(), "offsetInNanos": 0 },
                    }],
                }),
                true,
            ),
        ];
        for (operation, uri, entry, nested) in entries {
            let case = format!("{operation}, {variation}");
            let (status, answered) =
                call(&router, "POST", uri, Some(json!({ "entries": [entry] }))).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a per-entry failure is reported in the body, \
                 got {status} {answered}"
            );
            let reported = answered["errorEntries"]
                .as_array()
                .and_then(|entries| entries.first().cloned())
                .unwrap_or_else(|| panic!("case {case:?}: no error entry in {answered}"));
            let reported = if nested {
                reported["errors"]
                    .as_array()
                    .and_then(|errors| errors.first().cloned())
                    .unwrap_or_else(|| panic!("case {case:?}: no error in {reported}"))
            } else {
                reported
            };
            assert_eq!(
                reported["errorCode"].as_str().unwrap_or(""),
                NOT_FOUND,
                "case {case:?}: expected {NOT_FOUND}, got {reported}"
            );
            let expected = property_absence(asset, property);
            assert_eq!(
                reported["errorMessage"].as_str().unwrap_or(""),
                expected,
                "case {case:?}: expected {expected:?}, got {reported}"
            );
        }
    }

    // The pair whose halves both resolve is accepted by the write, so the rows
    // above are about resolution: nothing refuses a well-formed entry.
    let (status, answered) = call(
        &router,
        "POST",
        "/properties",
        Some(json!({ "entries": [{
            "entryId": "accepted",
            "assetId": asset_id,
            "propertyId": property_id,
            "propertyValues": [{
                "value": { "doubleValue": 72.5 },
                "timestamp": { "timeInSeconds": now_seconds(), "offsetInNanos": 0 },
            }],
        }]})),
    )
    .await;
    assert_eq!(status, 200, "the accepted write: got {status} {answered}");
    assert_eq!(
        answered["errorEntries"].as_array().map(Vec::len),
        Some(0),
        "a pair that resolves must be accepted, got {answered}"
    );
}

/// `CreateBulkImportJob` with one file and the `jobConfiguration` given.
async fn create_job(
    router: &MultiServiceRouter,
    job_name: &str,
    file_format: Option<Value>,
    job_configuration: Option<Value>,
) -> (u16, Value) {
    let mut file = json!({ "bucket": "sitewise-import", "key": "turbines/2026/01.csv" });
    if let Some(format) = file_format {
        file["fileFormat"] = format;
    }
    let mut body = json!({
        "jobName": job_name,
        "jobRoleArn": JOB_ROLE_ARN,
        "files": [file],
        "errorReportLocation": { "bucket": "sitewise-errors", "prefix": "jobs/" },
    });
    if let Some(configuration) = job_configuration {
        body["jobConfiguration"] = configuration;
    }
    call(router, "POST", "/jobs", Some(body)).await
}

/// A `jobName` for `case`: the modelled `BulkImportJobName` pattern admits
/// letters, numbers, spaces and `._:/-`, so the case's own punctuation is folded
/// to a separator the pattern accepts and the name stays unique per row.
fn job_name(case: &str) -> String {
    let spelled: String = case
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || character == ' ' {
                character
            } else {
                '-'
            }
        })
        .collect();
    format!("job {spelled}")
}

/// Column lists that describe NO usable row, each missing one part of a sample.
///
/// The catalog they are drawn from is the modelled `ColumnName` value set
/// (`smithy_query(query="shape", shape="ColumnName")` — ALIAS, ASSET_ID,
/// PROPERTY_ID, DATA_TYPE, TIMESTAMP_SECONDS, TIMESTAMP_NANO_OFFSET, QUALITY,
/// VALUE), written out here as the oracle; the rows differ along WHICH part the
/// list leaves out, including the half-stated asset-property identifier and the
/// two columns that only refine a sample.
fn unusable_column_lists() -> Vec<(&'static str, Value)> {
    vec![
        ("no column at all", json!([])),
        (
            "half of the asset-property identifier",
            json!(["ASSET_ID", "DATA_TYPE", "TIMESTAMP_SECONDS", "VALUE"]),
        ),
        (
            "no identifier",
            json!(["DATA_TYPE", "TIMESTAMP_SECONDS", "VALUE"]),
        ),
        (
            "no data type",
            json!(["ALIAS", "TIMESTAMP_SECONDS", "VALUE"]),
        ),
        ("no timestamp", json!(["ALIAS", "DATA_TYPE", "VALUE"])),
        (
            "an offset standing in for the timestamp",
            json!(["ALIAS", "DATA_TYPE", "TIMESTAMP_NANO_OFFSET", "VALUE"]),
        ),
        (
            "no value",
            json!(["ALIAS", "DATA_TYPE", "TIMESTAMP_SECONDS", "QUALITY"]),
        ),
    ]
}

/// Column lists that DO describe a usable row: the two identifier forms, at the
/// smallest list each admits and with every refining column added.
fn usable_column_lists() -> Vec<(&'static str, Value)> {
    vec![
        (
            "the alias form",
            json!(["ALIAS", "DATA_TYPE", "TIMESTAMP_SECONDS", "VALUE"]),
        ),
        (
            "the asset-property form",
            json!([
                "ASSET_ID",
                "PROPERTY_ID",
                "DATA_TYPE",
                "TIMESTAMP_SECONDS",
                "VALUE"
            ]),
        ),
        (
            "every column the model declares",
            json!([
                "ALIAS",
                "ASSET_ID",
                "PROPERTY_ID",
                "DATA_TYPE",
                "TIMESTAMP_SECONDS",
                "TIMESTAMP_NANO_OFFSET",
                "QUALITY",
                "VALUE"
            ]),
        ),
    ]
}

/// Rule 2: a CSV column list describing no usable row is the modelled 400 in the
/// service's own words, wherever the request states that format — on the job's
/// configuration or on one of its files — while a list that DOES describe one is
/// ACCEPTED, with no change to the account's storage configuration asked of the
/// caller first.
#[tokio::test]
async fn a_csv_column_list_that_describes_no_row_is_refused_and_a_usable_one_is_served() {
    let router = router();

    for (variation, columns) in unusable_column_lists() {
        for (where_stated, file_format, job_configuration) in [
            (
                "on the job configuration",
                None,
                Some(json!({ "fileFormat": { "csv": { "columnNames": columns } } })),
            ),
            (
                "on the file",
                Some(json!({ "csv": { "columnNames": columns } })),
                None,
            ),
        ] {
            let case = format!("{variation}, {where_stated}");
            let (status, answered) =
                create_job(&router, &job_name(&case), file_format, job_configuration).await;
            assert_eq!(
                status, 400,
                "case {case:?}: an unusable column list is a 400, got {status} {answered}"
            );
            assert_eq!(
                error_code(&answered),
                INVALID_REQUEST,
                "case {case:?}: expected {INVALID_REQUEST}, got {answered}"
            );
            assert_eq!(
                error_message(&answered),
                CSV_REFUSAL,
                "case {case:?}: expected {CSV_REFUSAL:?}, got {:?}",
                error_message(&answered)
            );
        }
    }

    // A list that DOES describe a row is served, and served on the account's
    // DEFAULT storage configuration: a job ingesting into the time series outside
    // a workspace is held to no precondition on the warm or cold tier, so nothing
    // has to be enabled before a bulk import can be created.
    for (variation, columns) in usable_column_lists() {
        let (status, answered) = create_job(
            &router,
            &job_name(variation),
            None,
            Some(json!({ "fileFormat": { "csv": { "columnNames": columns } } })),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {variation:?}: a usable column list must be accepted, got {status} {answered}"
        );
        assert_eq!(
            answered["jobName"].as_str(),
            Some(job_name(variation).as_str()),
            "case {variation:?}: the create reports the name it was given, got {answered}"
        );
        assert!(
            answered["jobStatus"].as_str().is_some_and(|status| !status.is_empty()),
            "case {variation:?}: the create reports the job's status, got {answered}"
        );
    }

    // And the SAME creates are served once a storage tier is enabled: enabling one
    // changes nothing about whether a bulk import may be created.
    let (status, stored) = put_storage(
        &router,
        // The `StorageType` and `WarmTierState` values the model declares
        // (`smithy_query(query="shape", shape="StorageType")`,
        // `shape="WarmTierState"`), written out here as the oracle.
        json!({ "storageType": "SITEWISE_DEFAULT_STORAGE", "warmTier": "ENABLED" }),
    )
    .await;
    assert_eq!(status, 200, "PutStorageConfiguration: got {status} {stored}");
    for (variation, columns) in usable_column_lists() {
        let (status, answered) = create_job(
            &router,
            &job_name(&format!("accepted {variation}")),
            None,
            Some(json!({ "fileFormat": { "csv": { "columnNames": columns } } })),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {variation:?}: a usable column list must be accepted, got {status} {answered}"
        );
    }

    // A refused create started no job: the listing holds only the accepted ones.
    let (status, listed) = call(&router, "GET", "/jobs", None).await;
    assert_eq!(status, 200, "ListBulkImportJobs: got {status} {listed}");
    assert_eq!(
        listed["jobSummaries"].as_array().map(Vec::len),
        Some(2 * usable_column_lists().len()),
        "only the accepted creates started a job, got {listed}"
    );
}

/// Rule 3: the data endpoint's constraint report quotes the value it rejected and
/// the member's expression WITHOUT the anchors the model wraps it in, while the
/// control plane's quotes neither.
///
/// The rows span the members and bindings this endpoint carries a
/// pattern-constrained value in (`resolution` and `nextToken` of
/// `GetAssetPropertyAggregates`, `smithy_query(query="operation",
/// operation="GetAssetPropertyAggregates")`), a value breaking its expression
/// alone and one breaking its expression and a `@length` bound at once, and one
/// control-plane row as the contrast.
#[tokio::test]
async fn the_data_endpoints_constraint_report_quotes_the_value_and_the_bare_expression() {
    let router = router();

    // The expressions the model declares, written out by hand as the oracle, with
    // the pair of anchors this endpoint drops already removed.
    let resolution = "1m|15m|1h|1d";
    let next_token = "[A-Za-z0-9+/=]+";

    // (case, the URI, the report the endpoint states)
    let rows: Vec<(&str, String, String)> = vec![
        (
            "a resolution outside its expression",
            format!(
                "/properties/aggregates?assetId={UNKNOWN_ID}&propertyId={OTHER_UNKNOWN_ID}\
                 &aggregateTypes=COUNT&resolution=2d&{WINDOW}"
            ),
            report(&[data_clause("2d", "resolution", &must_match(resolution))]),
        ),
        (
            "a second resolution outside it",
            format!(
                "/properties/aggregates?assetId={UNKNOWN_ID}&propertyId={OTHER_UNKNOWN_ID}\
                 &aggregateTypes=COUNT&resolution=7d&{WINDOW}"
            ),
            report(&[data_clause("7d", "resolution", &must_match(resolution))]),
        ),
        (
            "a resolution outside its expression and over its length",
            format!(
                "/properties/aggregates?assetId={UNKNOWN_ID}&propertyId={OTHER_UNKNOWN_ID}\
                 &aggregateTypes=COUNT&resolution=hour&{WINDOW}"
            ),
            report(&[
                data_clause("hour", "resolution", &must_match(resolution)),
                data_clause(
                    "hour",
                    "resolution",
                    "Member must have length less than or equal to 3",
                ),
            ]),
        ),
        (
            "a nextToken outside its expression",
            format!(
                "/properties/aggregates?assetId={UNKNOWN_ID}&propertyId={OTHER_UNKNOWN_ID}\
                 &aggregateTypes=COUNT&resolution=1m&nextToken=nottoken!&{WINDOW}"
            ),
            report(&[data_clause(
                "nottoken!",
                "nextToken",
                &must_match(next_token),
            )]),
        ),
    ];

    for (case, uri, expected) in &rows {
        let (status, answered) = call(&router, "GET", uri, None).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a broken constraint is a 400, got {status} {answered}"
        );
        assert_eq!(
            error_code(&answered),
            INVALID_REQUEST,
            "case {case:?}: expected {INVALID_REQUEST}, got {answered}"
        );
        assert_eq!(
            error_message(&answered),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            error_message(&answered)
        );
    }

    // The CONTROL plane states the same class of refusal without the value and
    // with the expression as the model declares it, anchors and all
    // (`smithy_query(query="shape", shape="AssetModelVersionFilter")`).
    let (status, answered) = call(
        &router,
        "GET",
        &format!("/asset-models/{UNKNOWN_ID}?assetModelVersion=active"),
        None,
    )
    .await;
    assert_eq!(status, 400, "the control plane: got {status} {answered}");
    let expected = report(&[format!(
        "Value at 'assetModelVersion' failed to satisfy constraint: {}",
        must_match("^(LATEST|ACTIVE)$")
    )]);
    assert_eq!(
        error_message(&answered),
        expected,
        "the control plane: expected {expected:?}, got {:?}",
        error_message(&answered)
    );
}

/// Rule 4: the aggregate read's answer is bounded by the SAMPLES the store holds for
/// the stream, not by the width of the range the request names — a window is
/// materialised only where a sample of the filtered quality falls in it. The rows
/// span the shortest and the longest modelled `Resolution` over a range covering
/// every instant the ingest window admits, so the widest span a caller can ask for is
/// answered out of the three samples the stream holds.
#[tokio::test]
async fn an_aggregate_answer_is_bounded_by_the_stored_samples_not_by_the_range() {
    let router = router();
    let (asset_id, property_id) = fixture(&router, "Turbine1").await;

    // Three samples, each in its own minute, so the one-minute grid has exactly three
    // windows to report however wide the queried range is.
    let newest = now_seconds();
    let written = [newest - 120, newest - 60, newest];
    for (at, second) in written.iter().enumerate() {
        let (status, answered) = call(
            &router,
            "POST",
            "/properties",
            Some(json!({ "entries": [{
                "entryId": format!("e{at}"),
                "assetId": asset_id,
                "propertyId": property_id,
                "propertyValues": [{
                    "value": { "doubleValue": 70.0 + at as f64 },
                    "timestamp": { "timeInSeconds": second, "offsetInNanos": 0 },
                }],
            }]})),
        )
        .await;
        assert_eq!(status, 200, "ingest {at}: got {status} {answered}");
        assert_eq!(
            answered["errorEntries"].as_array().map(Vec::len),
            Some(0),
            "ingest {at}: every entry must be accepted, got {answered}"
        );
    }

    // A range covering every instant a sample may carry, at each end of the modelled
    // resolution table (`smithy_query(query="shape", shape="Resolution")` — 1m, 15m,
    // 1h, 1d), asked for with the documented maximum page size.
    for resolution in ["1m", "15m", "1h", "1d"] {
        let (status, answered) = call(
            &router,
            "GET",
            &format!(
                "/properties/aggregates?assetId={asset_id}&propertyId={property_id}\
                 &aggregateTypes=COUNT&resolution={resolution}&maxResults=2500\
                 &startDate=1970-01-01T00:00:00Z&endDate=2100-01-01T00:00:00Z"
            ),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {resolution:?}: the widest range is answered, got {status} {answered}"
        );
        let reported = answered["aggregatedValues"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(
            !reported.is_empty() && reported.len() <= written.len(),
            "case {resolution:?}: expected at most one window per stored sample \
             ({} of them), got {} — an answer sized by the range rather than by the \
             data: {answered}",
            written.len(),
            reported.len()
        );
        // And every window reported really summarises stored data: the counts add up
        // to the samples written, so nothing was invented to fill the span.
        let counted: u64 = reported
            .iter()
            .map(|value| value["value"]["count"].as_f64().unwrap_or_default() as u64)
            .sum();
        assert_eq!(
            counted,
            written.len() as u64,
            "case {resolution:?}: expected the windows to count the samples written, \
             got {counted} in {answered}"
        );
    }
}

/// The sentence a read that named the ALIAS alongside both ids is refused with,
/// written out by hand as the oracle: entirely fixed text, carrying no id, no
/// alias and no member name from the request.
const OVER_SPECIFIED: &str = "Either an alias can be provided OR both property ID and asset \
                              ID. All three cannot be provided.";

/// The sentence a read that named NO complete identification form is refused
/// with, written out by hand as the oracle: a DIFFERENT sentence from
/// [`OVER_SPECIFIED`], because it is a different mistake. Also entirely fixed
/// text.
const UNDER_SPECIFIED: &str = "Both property ID and asset ID are required. Alternatively, an \
                               alias must be provided if the IDs are absent.";

/// The sentence a read whose window does not OPEN before it CLOSES is refused
/// with, written out by hand as the oracle: entirely fixed text, naming neither
/// bound.
const WINDOW_REFUSAL: &str = "Start date must be before end date.";

/// An alias no stream of this suite's store stands under, for a row that names
/// the alias beside the ids.
const SOME_ALIAS: &str = "/company/windfarm/3/turbine/7/temperature";

/// Every single-property read of this endpoint, as the URI it takes when
/// `identification` holds the query members that name the stream — none of them,
/// one of them, or all three. Everything else in each URI is only what the model
/// marks `@required` on that read, so what differs between rows is the
/// identification alone.
fn single_reads(identification: &[String]) -> Vec<(&'static str, String)> {
    // (operation, its route, the members it requires beside the identification)
    let reads: [(&'static str, &str, &str); 4] = [
        ("GetAssetPropertyValue", "/properties/latest", ""),
        ("GetAssetPropertyValueHistory", "/properties/history", ""),
        (
            "GetAssetPropertyAggregates",
            "/properties/aggregates",
            "aggregateTypes=COUNT&resolution=1m&startDate=2026-01-01T00:00:00Z\
             &endDate=2026-01-02T00:00:00Z",
        ),
        (
            "GetInterpolatedAssetPropertyValues",
            "/properties/interpolated",
            "startTimeInSeconds=1000&endTimeInSeconds=1100&intervalInSeconds=10\
             &quality=GOOD&type=LINEAR_INTERPOLATION",
        ),
    ];
    reads
        .into_iter()
        .map(|(operation, route, required)| {
            let mut query = identification.to_vec();
            if !required.is_empty() {
                query.push(required.to_string());
            }
            (operation, format!("{route}?{}", query.join("&")))
        })
        .collect()
}

/// Rule 5: the two property-identification mistakes are TWO sentences — naming
/// the alias beside both ids says so, and naming no complete form says that
/// instead — and every single-property read of this endpoint states the same two.
///
/// The rows are every combination of the three identification members being
/// present or absent, so the rule is pinned over the whole input class rather
/// than over the combinations one request happens to carry.
#[tokio::test]
async fn the_two_property_identification_mistakes_are_two_sentences() {
    let router = router();
    let (asset_id, property_id) = fixture(&router, "Turbine5").await;
    let asset = format!("assetId={asset_id}");
    let property = format!("propertyId={property_id}");
    let alias = format!("propertyAlias={SOME_ALIAS}");

    // (case, the identification members the request carries, the sentence)
    let rows: Vec<(&str, Vec<String>, &str)> = vec![
        (
            "the alias beside both ids",
            vec![asset.clone(), property.clone(), alias.clone()],
            OVER_SPECIFIED,
        ),
        (
            "an asset id with no property id",
            vec![asset.clone()],
            UNDER_SPECIFIED,
        ),
        (
            "a property id with no asset id",
            vec![property.clone()],
            UNDER_SPECIFIED,
        ),
        (
            "an asset id beside the alias",
            vec![asset.clone(), alias.clone()],
            UNDER_SPECIFIED,
        ),
        (
            "a property id beside the alias",
            vec![property.clone(), alias.clone()],
            UNDER_SPECIFIED,
        ),
        ("nothing at all", Vec::new(), UNDER_SPECIFIED),
    ];

    for (variation, identification, expected) in &rows {
        for (operation, uri) in single_reads(identification) {
            let case = format!("{operation}, {variation}");
            let (status, answered) = call(&router, "GET", &uri, None).await;
            assert_eq!(
                status, 400,
                "case {case:?}: an identification mistake is a 400, got {status} {answered}"
            );
            assert_eq!(
                error_code(&answered),
                INVALID_REQUEST,
                "case {case:?}: expected {INVALID_REQUEST}, got {answered}"
            );
            assert_eq!(
                error_message(&answered),
                *expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                error_message(&answered)
            );
        }
    }

    // The two forms that DO name a stream are not refused by this check at all:
    // the complete pair is served, and the alias alone gets as far as resolving
    // the stream it names — so the rows above are about the identification and
    // not about the reads.
    for (operation, uri) in single_reads(&[asset.clone(), property.clone()]) {
        let (status, answered) = call(&router, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "{operation}: the complete pair is served, got {status} {answered}"
        );
    }
    for (operation, uri) in single_reads(std::slice::from_ref(&alias)) {
        let (status, answered) = call(&router, "GET", &uri, None).await;
        assert_eq!(
            status, 404,
            "{operation}: the alias alone names a stream to resolve, got {status} {answered}"
        );
        assert_eq!(
            error_code(&answered),
            NOT_FOUND,
            "{operation}: expected {NOT_FOUND}, got {answered}"
        );
    }
}

/// Rule 6: a read whose window does not OPEN before it CLOSES names no range at
/// all, so it is refused — in ONE sentence across every read of this endpoint
/// that takes a window, and for both ways a window can fail that: a start after
/// the end, and a start ON it.
#[tokio::test]
async fn a_window_that_does_not_open_before_it_closes_is_one_sentence() {
    let router = router();
    let (asset_id, property_id) = fixture(&router, "Turbine6").await;
    let pair = format!("assetId={asset_id}&propertyId={property_id}");

    // (case, the window members each read carries). The two timestamp readers
    // bind the bounds as `date-time` query members and the interpolated one as
    // epoch seconds, so each row spells the same two instants in the form its
    // read takes.
    let rows: [(&str, &str, &str); 2] = [
        (
            "a start after the end",
            "startDate=2026-01-02T00:00:00Z&endDate=2026-01-01T00:00:00Z",
            "startTimeInSeconds=1100&endTimeInSeconds=1000",
        ),
        (
            "a start equal to the end",
            "startDate=2026-01-01T00:00:00Z&endDate=2026-01-01T00:00:00Z",
            "startTimeInSeconds=1000&endTimeInSeconds=1000",
        ),
    ];

    for (variation, dated, seconds) in rows {
        let reads: [(&str, String); 3] = [
            (
                "GetAssetPropertyValueHistory",
                format!("/properties/history?{pair}&{dated}"),
            ),
            (
                "GetAssetPropertyAggregates",
                format!(
                    "/properties/aggregates?{pair}&aggregateTypes=COUNT&resolution=1m&{dated}"
                ),
            ),
            (
                "GetInterpolatedAssetPropertyValues",
                format!(
                    "/properties/interpolated?{pair}&{seconds}&intervalInSeconds=10\
                     &quality=GOOD&type=LINEAR_INTERPOLATION"
                ),
            ),
        ];
        for (operation, uri) in reads {
            let case = format!("{operation}, {variation}");
            let (status, answered) = call(&router, "GET", &uri, None).await;
            assert_eq!(
                status, 400,
                "case {case:?}: such a window is a 400, got {status} {answered}"
            );
            assert_eq!(
                error_code(&answered),
                INVALID_REQUEST,
                "case {case:?}: expected {INVALID_REQUEST}, got {answered}"
            );
            assert_eq!(
                error_message(&answered),
                WINDOW_REFUSAL,
                "case {case:?}: expected {WINDOW_REFUSAL:?}, got {:?}",
                error_message(&answered)
            );
        }
    }

    // A window one second wide IS a range, so each of those reads answers it:
    // what the rows above pin is the bound, not the reads.
    let opens = [
        (
            "GetAssetPropertyValueHistory",
            format!("/properties/history?{pair}&startDate=2026-01-01T00:00:00Z\
                     &endDate=2026-01-01T00:00:01Z"),
        ),
        (
            "GetAssetPropertyAggregates",
            format!(
                "/properties/aggregates?{pair}&aggregateTypes=COUNT&resolution=1m\
                 &startDate=2026-01-01T00:00:00Z&endDate=2026-01-01T00:00:01Z"
            ),
        ),
        (
            "GetInterpolatedAssetPropertyValues",
            format!(
                "/properties/interpolated?{pair}&startTimeInSeconds=1000\
                 &endTimeInSeconds=1001&intervalInSeconds=10&quality=GOOD\
                 &type=LINEAR_INTERPOLATION"
            ),
        ),
    ];
    for (operation, uri) in opens {
        let (status, answered) = call(&router, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "{operation}: a window one second wide is served, got {status} {answered}"
        );
    }
}

/// The three batch READS of this endpoint, each as
/// `(operation, route, the entry to send)`: the entry carries `identification`
/// plus whatever that read's own model marks `@required`, so what differs between
/// rows is the identification and the window alone.
///
/// The latest-value read's entry has no window members at all, so only the two
/// windowed reads carry `window`.
fn batch_reads(identification: &Value, window: (i64, i64)) -> Vec<(&'static str, &str, Value)> {
    let (start, end) = window;
    let mut latest = identification.clone();
    latest["entryId"] = json!("probe");
    let mut history = latest.clone();
    history["startDate"] = json!(start);
    history["endDate"] = json!(end);
    let mut aggregates = history.clone();
    aggregates["aggregateTypes"] = json!(["COUNT"]);
    aggregates["resolution"] = json!("1m");
    vec![
        (
            "BatchGetAssetPropertyValue",
            "/properties/batch/latest",
            latest,
        ),
        (
            "BatchGetAssetPropertyValueHistory",
            "/properties/batch/history",
            history,
        ),
        (
            "BatchGetAssetPropertyAggregates",
            "/properties/batch/aggregates",
            aggregates,
        ),
    ]
}

/// The batch WRITE's entry for `identification`, carrying one in-window value, as
/// `(operation, route, the entry to send)`.
fn batch_write(identification: &Value) -> (&'static str, &str, Value) {
    let mut entry = identification.clone();
    entry["entryId"] = json!("probe");
    entry["propertyValues"] = json!([{
        "value": { "doubleValue": 72.5 },
        "timestamp": { "timeInSeconds": now_seconds(), "offsetInNanos": 0 },
    }]);
    ("BatchPutAssetPropertyValue", "/properties", entry)
}

/// `sentence` as a batch READ reports it for one entry: the entry's members are
/// validated as a group, so what the entry failed is reported as the LIST it is.
/// Written out by hand here as the oracle — the brackets included.
fn as_a_list(sentence: &str) -> String {
    format!("[{sentence}]")
}

/// The first error a batch answer reports for its single entry: the batch WRITE
/// nests one refusal per timestamp inside the entry, the batch reads report one
/// per entry.
fn reported_error(answered: &Value, nested: bool, case: &str) -> Value {
    let entry = answered["errorEntries"]
        .as_array()
        .and_then(|entries| entries.first().cloned())
        .unwrap_or_else(|| panic!("case {case:?}: no error entry in {answered}"));
    if nested {
        entry["errors"]
            .as_array()
            .and_then(|errors| errors.first().cloned())
            .unwrap_or_else(|| panic!("case {case:?}: no error in {entry}"))
    } else {
        entry
    }
}

/// Rule 7: an entry's own VALIDATION failure is reported per entry with the
/// request still answered 200 — a batch READ stating the single reads' sentence as
/// the list of findings it is (bracketed), and the batch WRITE stating that same
/// sentence itself.
///
/// The rows span the whole class the rule generalises over: every combination of
/// the three identification members that names no one stream, and both ways a
/// window can fail to open before it closes. Each expected string is built from
/// the hand-written sentences above, so no row can pass by matching a template of
/// the emulator's own.
#[tokio::test]
async fn a_batch_entrys_validation_failure_is_reported_per_entry() {
    let router = router();
    let (asset_id, property_id) = fixture(&router, "Turbine7").await;
    let asset = json!({ "assetId": asset_id });
    let property = json!({ "propertyId": property_id });
    let both = json!({ "assetId": asset_id, "propertyId": property_id });
    let all_three = json!({
        "assetId": asset_id,
        "propertyId": property_id,
        "propertyAlias": SOME_ALIAS,
    });

    // (case, the identification members the entry carries, the sentence)
    let identification: Vec<(&str, Value, &str)> = vec![
        ("the alias beside both ids", all_three, OVER_SPECIFIED),
        ("an asset id with no property id", asset, UNDER_SPECIFIED),
        (
            "a property id with no asset id",
            property.clone(),
            UNDER_SPECIFIED,
        ),
        (
            "an asset id beside the alias",
            json!({ "assetId": asset_id, "propertyAlias": SOME_ALIAS }),
            UNDER_SPECIFIED,
        ),
        (
            "a property id beside the alias",
            json!({ "propertyId": property_id, "propertyAlias": SOME_ALIAS }),
            UNDER_SPECIFIED,
        ),
        ("nothing at all", json!({}), UNDER_SPECIFIED),
    ];

    // A window that DOES open before it closes, so an identification row is
    // refused for its identification and nothing else.
    let open_window = (1_767_225_600_i64, 1_767_312_000_i64);
    for (variation, members, sentence) in &identification {
        for (operation, uri, entry) in batch_reads(members, open_window) {
            let case = format!("{operation}, {variation}");
            let (status, answered) =
                call(&router, "POST", uri, Some(json!({ "entries": [entry] }))).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a per-entry failure is reported in the body, \
                 got {status} {answered}"
            );
            let reported = reported_error(&answered, false, &case);
            assert_eq!(
                reported["errorCode"].as_str().unwrap_or(""),
                INVALID_REQUEST,
                "case {case:?}: expected {INVALID_REQUEST}, got {reported}"
            );
            let expected = as_a_list(sentence);
            assert_eq!(
                reported["errorMessage"].as_str().unwrap_or(""),
                expected,
                "case {case:?}: expected {expected:?}, got {reported}"
            );
        }

        // The WRITE reports the sentence itself: its entry carries the findings
        // of its own values, so the entry's refusal is not a list.
        let (operation, uri, entry) = batch_write(members);
        let case = format!("{operation}, {variation}");
        let (status, answered) =
            call(&router, "POST", uri, Some(json!({ "entries": [entry] }))).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a per-entry failure is reported in the body, \
             got {status} {answered}"
        );
        let reported = reported_error(&answered, true, &case);
        assert_eq!(
            reported["errorCode"].as_str().unwrap_or(""),
            INVALID_REQUEST,
            "case {case:?}: expected {INVALID_REQUEST}, got {reported}"
        );
        assert_eq!(
            reported["errorMessage"].as_str().unwrap_or(""),
            *sentence,
            "case {case:?}: expected {sentence:?}, got {reported}"
        );
    }

    // (case, the window the entry names) — both ways a window fails to open
    // before it closes.
    let windows: [(&str, (i64, i64)); 2] = [
        ("a start after the end", (1_767_312_000, 1_767_225_600)),
        ("a start equal to the end", (1_767_225_600, 1_767_225_600)),
    ];
    for (variation, window) in windows {
        // Only the two WINDOWED reads have a window to fail: the latest-value
        // read's entry carries none.
        for (operation, uri, entry) in batch_reads(&both, window)
            .into_iter()
            .filter(|(operation, ..)| *operation != "BatchGetAssetPropertyValue")
        {
            let case = format!("{operation}, {variation}");
            let (status, answered) =
                call(&router, "POST", uri, Some(json!({ "entries": [entry] }))).await;
            assert_eq!(
                status, 200,
                "case {case:?}: a per-entry failure is reported in the body, \
                 got {status} {answered}"
            );
            let reported = reported_error(&answered, false, &case);
            assert_eq!(
                reported["errorCode"].as_str().unwrap_or(""),
                INVALID_REQUEST,
                "case {case:?}: expected {INVALID_REQUEST}, got {reported}"
            );
            let expected = as_a_list(WINDOW_REFUSAL);
            assert_eq!(
                reported["errorMessage"].as_str().unwrap_or(""),
                expected,
                "case {case:?}: expected {expected:?}, got {reported}"
            );
        }
    }

    // An entry that IS well formed is not refused by any of this: the pair that
    // resolves is served by every read of the family and accepted by the write.
    for (operation, uri, entry) in batch_reads(&both, open_window) {
        let (status, answered) =
            call(&router, "POST", uri, Some(json!({ "entries": [entry] }))).await;
        assert_eq!(
            status, 200,
            "{operation}: a well-formed entry is answered, got {status} {answered}"
        );
        assert_eq!(
            answered["errorEntries"].as_array().map(Vec::len),
            Some(0),
            "{operation}: a well-formed entry is no error entry, got {answered}"
        );
    }
    let (operation, uri, entry) = batch_write(&both);
    let (status, answered) =
        call(&router, "POST", uri, Some(json!({ "entries": [entry] }))).await;
    assert_eq!(
        status, 200,
        "{operation}: a well-formed entry is accepted, got {status} {answered}"
    );
    assert_eq!(
        answered["errorEntries"].as_array().map(Vec::len),
        Some(0),
        "{operation}: a well-formed entry is no error entry, got {answered}"
    );
}

/// The sentence a batch request that uses one `entryId` twice is refused with,
/// written out by hand as the oracle: entirely fixed text, naming nothing of the
/// request.
const REPEATED_ENTRY_ID: &str = "Entry Id is not unique";

/// Rule 8: an `entryId` keys the entry's result in the answer, so a request that
/// uses one twice names no single entry and is refused WHOLE — no entry read, no
/// value stored — by every batch operation of this endpoint.
///
/// The rows span the shapes a repeat takes (adjacent, far apart, three times) and
/// the control row of distinct ids, which every operation answers.
#[tokio::test]
async fn a_repeated_entry_id_refuses_the_whole_batch() {
    let router = router();
    let (asset_id, property_id) = fixture(&router, "Turbine8").await;
    let both = json!({ "assetId": asset_id, "propertyId": property_id });
    let window = (now_seconds() - 3_600, now_seconds() + 600);

    // (case, the entryId of each entry of the request, whether it is refused)
    let rows: [(&str, &[&str], bool); 4] = [
        ("distinct ids", &["one", "two", "three"], false),
        ("a repeat straight away", &["twin", "twin"], true),
        ("a repeat far apart", &["a", "b", "c", "b"], true),
        ("one id three times", &["z", "z", "z"], true),
    ];

    for (at_row, (variation, ids, refused)) in rows.into_iter().enumerate() {
        // Timestamps of this row alone, so a value a refused row would have
        // written cannot land on a timestamp an accepted row already holds (a
        // same-timestamp re-put of the same quality overwrites rather than adds).
        let row_base = now_seconds() - 120 - 10 * at_row as i64;
        // Every batch operation of the endpoint, each sending the row's ids.
        let mut requests: Vec<(&str, &str, Vec<Value>)> = batch_reads(&both, window)
            .into_iter()
            .map(|(operation, uri, entry)| {
                let entries = ids
                    .iter()
                    .map(|id| {
                        let mut entry = entry.clone();
                        entry["entryId"] = json!(id);
                        entry
                    })
                    .collect();
                (operation, uri, entries)
            })
            .collect();
        let (operation, uri, entry) = batch_write(&both);
        requests.push((
            operation,
            uri,
            ids.iter()
                .enumerate()
                .map(|(at, id)| {
                    let mut entry = entry.clone();
                    entry["entryId"] = json!(id);
                    // A timestamp of its own per entry of the row, so a stored
                    // value can be told from every other row's.
                    entry["propertyValues"] = json!([{
                        "value": { "doubleValue": 10.0 + at as f64 },
                        "timestamp": {
                            "timeInSeconds": row_base - at as i64,
                            "offsetInNanos": 0,
                        },
                    }]);
                    entry
                })
                .collect(),
        ));

        for (operation, uri, entries) in requests {
            let case = format!("{operation}, {variation}");
            let sent = entries.len();
            let (status, answered) =
                call(&router, "POST", uri, Some(json!({ "entries": entries }))).await;
            if refused {
                assert_eq!(
                    status, 400,
                    "case {case:?}: a repeated entryId refuses the whole request, \
                     got {status} {answered}"
                );
                assert_eq!(
                    error_code(&answered),
                    INVALID_REQUEST,
                    "case {case:?}: expected {INVALID_REQUEST}, got {answered}"
                );
                assert_eq!(
                    error_message(&answered),
                    REPEATED_ENTRY_ID,
                    "case {case:?}: expected {REPEATED_ENTRY_ID:?}, got {:?}",
                    error_message(&answered)
                );
                // Refused WHOLE: not one entry of the request is reported in any
                // form.
                for member in ["errorEntries", "successEntries", "skippedEntries"] {
                    assert!(
                        answered.get(member).is_none(),
                        "case {case:?}: a whole-request refusal reports no {member}, \
                         got {answered}"
                    );
                }
            } else {
                assert_eq!(
                    status, 200,
                    "case {case:?}: distinct ids are answered, got {status} {answered}"
                );
                let refused = answered["errorEntries"].as_array().map_or(0, Vec::len);
                match answered["successEntries"].as_array() {
                    // A batch READ reports every entry it answered, so each of
                    // the row's distinct ids appears exactly once.
                    Some(served) => assert_eq!(
                        served.len() + refused,
                        sent,
                        "case {case:?}: every entry is reported once, got {answered}"
                    ),
                    // The WRITE answers only the entries it REFUSED, so an
                    // accepted request names none of them.
                    None => assert_eq!(
                        refused, 0,
                        "case {case:?}: every entry must be stored, got {answered}"
                    ),
                }
            }
        }
    }

    // Nothing a refused WRITE named was stored: the only values the property
    // holds are the control row's, which named distinct ids.
    let (status, history) = call(
        &router,
        "GET",
        &format!("/properties/history?assetId={asset_id}&propertyId={property_id}"),
        None,
    )
    .await;
    assert_eq!(status, 200, "the history read: got {status} {history}");
    let stored: Vec<f64> = history["assetPropertyValueHistory"]
        .as_array()
        .unwrap_or_else(|| panic!("no history in {history}"))
        .iter()
        .filter_map(|value| value["value"]["doubleValue"].as_f64())
        .collect();
    // The control row wrote one value per distinct id (10.0, 11.0, 12.0); every
    // refused row would have written 10.0 again at a timestamp of its own, so a
    // store holding more than those three means a refused request was applied.
    assert_eq!(
        stored.len(),
        3,
        "a refused request stores nothing, so only the accepted row's values are \
         held, got {stored:?}"
    );
}

/// The sentence the data endpoint reports an ALIAS that stands for no property
/// with, written out by hand as the oracle: an alias is one property lookup too,
/// so the absence names the PROPERTY and the dimension the request addressed it
/// by.
fn alias_absence(alias: &str) -> String {
    format!("Property not found (Property Alias = {alias})")
}

/// The entry of a reported list that carries `entry_id`, if the list holds one.
fn entry_named<'a>(list: &'a Value, entry_id: &str) -> Option<&'a Value> {
    list.as_array()?
        .iter()
        .find(|entry| entry["entryId"] == entry_id)
}

/// One refusable entry of the table below:
/// `(entryId, case, the identification members, the window the entry names,
/// whether only the WINDOWED reads can carry the row, the code, the message)`.
type RefusedRow = (
    &'static str,
    &'static str,
    Value,
    (i64, i64),
    bool,
    &'static str,
    String,
);

/// The `entryId` of the one entry that RESOLVES, used where a served entry rides
/// beside refused ones.
const SERVED_ENTRY_ID: &str = "served";

/// Rule 9: a batch READ answers every entry of one request INDEPENDENTLY and keys
/// each refusal by that entry's own `entryId`, so a request whose every entry is
/// refused still answers HTTP 200 and reports each entry with its own code and
/// message — a resolution failure in the data endpoint's not-found wording, a
/// validation failure as the bracketed list of findings it is — and a served entry
/// beside them is answered under its own id.
///
/// The rows span the whole class the rule generalises over: every way an entry can
/// fail to resolve (either half of the pair, both halves, an alias nothing stands
/// under) and every way it can fail validation (each identification combination
/// that names no one stream, and a window that does not open before it closes).
/// They all ride in ONE request, so a handler that reported one entry's refusal
/// under another entry's id, or that let one refused entry sink the request, fails.
#[tokio::test]
async fn every_refused_entry_of_a_batch_read_is_keyed_by_its_own_entry_id() {
    let router = router();
    let (asset_id, property_id) = fixture(&router, "Turbine9").await;
    let both = json!({ "assetId": asset_id, "propertyId": property_id });

    // One reading inside the window below, so the served control entry has a
    // sample to report; the value is the one this request sent, so the assertion
    // has an oracle of its own.
    let (_, put_route, seed) = batch_write(&both);
    let (status, stored) = call(
        &router,
        "POST",
        put_route,
        Some(json!({ "entries": [seed] })),
    )
    .await;
    assert_eq!(status, 200, "seeding one reading: got {status} {stored}");
    assert_eq!(
        stored["errorEntries"].as_array().map(Vec::len),
        Some(0),
        "seeding one reading: the entry must be accepted, got {stored}"
    );

    // A window that DOES open before it closes and holds the seeded reading, so a
    // row is refused for what it names and nothing else.
    let open_window = (now_seconds() - 3_600, now_seconds() + 600);

    let rows: Vec<RefusedRow> = vec![
        (
            "unknown-asset",
            "an asset id nothing was created under, beside a property that exists",
            json!({ "assetId": UNKNOWN_ID, "propertyId": property_id }),
            open_window,
            false,
            NOT_FOUND,
            property_absence(UNKNOWN_ID, &property_id),
        ),
        (
            "unknown-property",
            "an asset that exists, beside a property id nothing minted",
            json!({ "assetId": asset_id, "propertyId": UNKNOWN_ID }),
            open_window,
            false,
            NOT_FOUND,
            property_absence(&asset_id, UNKNOWN_ID),
        ),
        (
            "unknown-pair",
            "both halves of the pair absent",
            json!({ "assetId": UNKNOWN_ID, "propertyId": OTHER_UNKNOWN_ID }),
            open_window,
            false,
            NOT_FOUND,
            property_absence(UNKNOWN_ID, OTHER_UNKNOWN_ID),
        ),
        (
            "unbound-alias",
            "an alias no property stands under",
            json!({ "propertyAlias": SOME_ALIAS }),
            open_window,
            false,
            NOT_FOUND,
            alias_absence(SOME_ALIAS),
        ),
        (
            "property-only",
            "a property id with no asset id and no alias",
            json!({ "propertyId": property_id }),
            open_window,
            false,
            INVALID_REQUEST,
            as_a_list(UNDER_SPECIFIED),
        ),
        (
            "asset-only",
            "an asset id with no property id and no alias",
            json!({ "assetId": asset_id }),
            open_window,
            false,
            INVALID_REQUEST,
            as_a_list(UNDER_SPECIFIED),
        ),
        (
            "nothing-at-all",
            "an entry naming no identification member at all",
            json!({}),
            open_window,
            false,
            INVALID_REQUEST,
            as_a_list(UNDER_SPECIFIED),
        ),
        (
            "all-three",
            "the alias beside both ids",
            json!({
                "assetId": asset_id,
                "propertyId": property_id,
                "propertyAlias": SOME_ALIAS,
            }),
            open_window,
            false,
            INVALID_REQUEST,
            as_a_list(OVER_SPECIFIED),
        ),
        (
            "inverted-window",
            "a resolving pair over a window that closes before it opens",
            both.clone(),
            (open_window.1, open_window.0),
            true,
            INVALID_REQUEST,
            as_a_list(WINDOW_REFUSAL),
        ),
    ];

    // (operation, whether its own entry carries a window at all) — the
    // latest-value read's entry has no window members, so the window row is not
    // one of its inputs.
    let reads: [(&str, bool); 3] = [
        ("BatchGetAssetPropertyValue", false),
        ("BatchGetAssetPropertyValueHistory", true),
        ("BatchGetAssetPropertyAggregates", true),
    ];

    for (operation, windowed) in reads {
        let mut route = String::new();
        let mut entries: Vec<Value> = Vec::new();
        let mut expected: Vec<(&str, &str, &str, &String)> = Vec::new();
        for (entry_id, variation, members, window, needs_window, code, message) in &rows {
            if *needs_window && !windowed {
                continue;
            }
            let (_, uri, mut entry) = batch_reads(members, *window)
                .into_iter()
                .find(|(named, ..)| *named == operation)
                .unwrap_or_else(|| panic!("{operation} is a batch read of this endpoint"));
            route = uri.to_string();
            entry["entryId"] = json!(entry_id);
            entries.push(entry);
            expected.push((entry_id, variation, code, message));
        }

        let (status, answered) = call(
            &router,
            "POST",
            &route,
            Some(json!({ "entries": entries.clone() })),
        )
        .await;
        assert_eq!(
            status, 200,
            "{operation}: a request whose every entry is refused is still answered, \
             got {status} {answered}"
        );
        assert_eq!(
            answered["errorEntries"].as_array().map(Vec::len),
            Some(expected.len()),
            "{operation}: every refused entry is reported exactly once, got {answered}"
        );
        assert_eq!(
            answered["successEntries"].as_array().map(Vec::len),
            Some(0),
            "{operation}: no entry of this request can be served, got {answered}"
        );
        assert_eq!(
            answered["skippedEntries"].as_array().map(Vec::len),
            Some(0),
            "{operation}: no earlier page processed anything, got {answered}"
        );
        for (entry_id, variation, code, message) in &expected {
            let case = format!("{operation}, {variation}");
            let reported = entry_named(&answered["errorEntries"], entry_id)
                .unwrap_or_else(|| panic!("case {case:?}: no error entry {entry_id} in {answered}"));
            assert_eq!(
                reported["errorCode"].as_str().unwrap_or(""),
                *code,
                "case {case:?}: expected {code}, got {reported}"
            );
            assert_eq!(
                reported["errorMessage"].as_str().unwrap_or(""),
                message.as_str(),
                "case {case:?}: expected {message:?}, got {reported}"
            );
        }

        // The same entries with ONE entry that resolves appended: the served entry
        // and the refused ones ride in the same answer, each under its own id, so
        // neither kind can displace the other.
        let (_, _, mut served) = batch_reads(&both, open_window)
            .into_iter()
            .find(|(named, ..)| *named == operation)
            .unwrap_or_else(|| panic!("{operation} is a batch read of this endpoint"));
        served["entryId"] = json!(SERVED_ENTRY_ID);
        let mut mixed = entries;
        mixed.push(served);
        let (status, answered) = call(
            &router,
            "POST",
            &route,
            Some(json!({ "entries": mixed })),
        )
        .await;
        assert_eq!(
            status, 200,
            "{operation}: a served entry beside refused ones is answered, \
             got {status} {answered}"
        );
        assert!(
            entry_named(&answered["successEntries"], SERVED_ENTRY_ID).is_some(),
            "{operation}: the entry that resolves is reported under its own id, \
             got {answered}"
        );
        assert_eq!(
            answered["errorEntries"].as_array().map(Vec::len),
            Some(expected.len()),
            "{operation}: a served entry changes no other entry's report, got {answered}"
        );
        for (entry_id, variation, code, message) in &expected {
            let case = format!("{operation}, {variation}, beside a served entry");
            let reported = entry_named(&answered["errorEntries"], entry_id)
                .unwrap_or_else(|| panic!("case {case:?}: no error entry {entry_id} in {answered}"));
            assert_eq!(
                reported["errorCode"].as_str().unwrap_or(""),
                *code,
                "case {case:?}: expected {code}, got {reported}"
            );
            assert_eq!(
                reported["errorMessage"].as_str().unwrap_or(""),
                message.as_str(),
                "case {case:?}: expected {message:?}, got {reported}"
            );
        }
    }
}

/// One row of the uniqueness table below: `(case, the entries of the request as
/// `(entryId, identification)`, whether the request is refused whole)`.
type UniquenessRow<'a> = (&'a str, Vec<(&'a str, Value)>, bool);

/// Rule 10: `entryId` uniqueness is a REQUEST-level rule of the batch reads,
/// checked before any entry is resolved — so a request that repeats one is refused
/// WHOLE, whatever its entries would otherwise have been answered with, and the
/// same entries under distinct ids are each answered under their own id.
///
/// The rows span what the repeated entries would have been: two that resolve, two
/// that identify nothing (which, were the check run after resolution, would come
/// back as per-entry reports with the request answered 200), one of each, and a
/// repeat sitting among distinct ids — against the control row of distinct ids,
/// which every read answers from the seeded reading.
#[tokio::test]
async fn a_repeated_entry_id_is_refused_before_any_entry_is_resolved() {
    let router = router();
    let (asset_id, property_id) = fixture(&router, "Turbine10").await;
    let both = json!({ "assetId": asset_id, "propertyId": property_id });

    // One reading for the control row to report, and the value this request sent
    // as the oracle for what the control row must carry back.
    let (_, put_route, seed) = batch_write(&both);
    let seeded_value = seed["propertyValues"][0]["value"]["doubleValue"]
        .as_f64()
        .unwrap_or_else(|| panic!("no seeded double in {seed}"));
    let (status, stored) = call(
        &router,
        "POST",
        put_route,
        Some(json!({ "entries": [seed] })),
    )
    .await;
    assert_eq!(status, 200, "seeding one reading: got {status} {stored}");
    assert_eq!(
        stored["errorEntries"].as_array().map(Vec::len),
        Some(0),
        "seeding one reading: the entry must be accepted, got {stored}"
    );
    let window = (now_seconds() - 3_600, now_seconds() + 600);
    let absent_pair = json!({ "assetId": UNKNOWN_ID, "propertyId": property_id });

    // (case, the entries of the request as `(entryId, identification)`, whether
    // the request is refused whole)
    let rows: Vec<UniquenessRow<'_>> = vec![
        (
            "one id over two entries that would both be served",
            vec![("twin", both.clone()), ("twin", both.clone())],
            true,
        ),
        (
            "one id over two entries that identify nothing",
            vec![("twin", json!({})), ("twin", json!({}))],
            true,
        ),
        (
            "one id over a resolving entry and an unresolvable one",
            vec![("twin", both.clone()), ("twin", absent_pair.clone())],
            true,
        ),
        (
            "a repeat sitting among distinct ids",
            vec![
                ("first", both.clone()),
                ("second", json!({})),
                ("first", both.clone()),
            ],
            true,
        ),
        (
            "distinct ids over the same property and window",
            vec![("first", both.clone()), ("second", both.clone())],
            false,
        ),
    ];

    for (variation, request, refused) in &rows {
        for operation in [
            "BatchGetAssetPropertyValue",
            "BatchGetAssetPropertyValueHistory",
            "BatchGetAssetPropertyAggregates",
        ] {
            let case = format!("{operation}, {variation}");
            let mut route = String::new();
            let entries: Vec<Value> = request
                .iter()
                .map(|(entry_id, members)| {
                    let (_, uri, mut entry) = batch_reads(members, window)
                        .into_iter()
                        .find(|(named, ..)| *named == operation)
                        .unwrap_or_else(|| {
                            panic!("{operation} is a batch read of this endpoint")
                        });
                    route = uri.to_string();
                    entry["entryId"] = json!(entry_id);
                    entry
                })
                .collect();
            let sent = entries.len();
            let (status, answered) = call(
                &router,
                "POST",
                &route,
                Some(json!({ "entries": entries })),
            )
            .await;
            if *refused {
                assert_eq!(
                    status, 400,
                    "case {case:?}: a repeated entryId refuses the whole request, \
                     got {status} {answered}"
                );
                assert_eq!(
                    error_code(&answered),
                    INVALID_REQUEST,
                    "case {case:?}: expected {INVALID_REQUEST}, got {answered}"
                );
                assert_eq!(
                    error_message(&answered),
                    REPEATED_ENTRY_ID,
                    "case {case:?}: expected {REPEATED_ENTRY_ID:?}, got {:?}",
                    error_message(&answered)
                );
                // Refused BEFORE resolution: no entry of the request is reported
                // in any form, not even the ones that identify nothing.
                for member in ["errorEntries", "successEntries", "skippedEntries"] {
                    assert!(
                        answered.get(member).is_none(),
                        "case {case:?}: a whole-request refusal reports no {member}, \
                         got {answered}"
                    );
                }
            } else {
                assert_eq!(
                    status, 200,
                    "case {case:?}: distinct ids are answered, got {status} {answered}"
                );
                assert_eq!(
                    answered["errorEntries"].as_array().map(Vec::len),
                    Some(0),
                    "case {case:?}: every entry resolves, got {answered}"
                );
                assert_eq!(
                    answered["successEntries"].as_array().map(Vec::len),
                    Some(sent),
                    "case {case:?}: every entry is answered under its own id, \
                     got {answered}"
                );
                for (entry_id, _) in request {
                    let served = entry_named(&answered["successEntries"], entry_id)
                        .unwrap_or_else(|| {
                            panic!("case {case:?}: no success entry {entry_id} in {answered}")
                        });
                    assert!(
                        reports_the_seeded_value(operation, served, seeded_value),
                        "case {case:?}: entry {entry_id} must report the seeded \
                         reading {seeded_value}, got {served}"
                    );
                }
            }
        }
    }
}

/// Whether a success entry of `operation` reports the seeded reading: each batch
/// read carries its answer in its own member, so what counts as "the reading is
/// there" is that read's own shape.
fn reports_the_seeded_value(operation: &str, entry: &Value, seeded: f64) -> bool {
    match operation {
        // `BatchGetAssetPropertyValueSuccessEntry$assetPropertyValue` — the one
        // latest value of the stream.
        "BatchGetAssetPropertyValue" => {
            entry["assetPropertyValue"]["value"]["doubleValue"].as_f64() == Some(seeded)
        }
        // `BatchGetAssetPropertyValueHistorySuccessEntry$assetPropertyValueHistory`
        // — the samples inside the entry's window.
        "BatchGetAssetPropertyValueHistory" => entry["assetPropertyValueHistory"]
            .as_array()
            .is_some_and(|samples| {
                samples
                    .iter()
                    .any(|sample| sample["value"]["doubleValue"].as_f64() == Some(seeded))
            }),
        // `BatchGetAssetPropertyAggregatesSuccessEntry$aggregatedValues` — one
        // window per resolution interval that holds a sample, so the COUNT the
        // entry asks for is the one sample this suite seeded.
        "BatchGetAssetPropertyAggregates" => entry["aggregatedValues"]
            .as_array()
            .is_some_and(|windows| {
                windows
                    .iter()
                    .any(|window| window["value"]["count"].as_f64() == Some(1.0))
            }),
        other => panic!("{other} is not a batch read of this endpoint"),
    }
}

