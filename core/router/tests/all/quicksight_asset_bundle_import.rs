// SPDX-License-Identifier: CC0-1.0

//! QuickSight Asset Bundle import jobs: the start that records one and imports what its file
//! carries, and the read that reports it, over the wire.
//!
//! RULE under test: **an Asset Bundle import job is identified by
//! `(AwsAccountId, AssetBundleImportJobId)`; `StartAssetBundleImportJob` records it with the
//! choices the request submitted and imports the assets the file it was given carries into
//! that account — each one created, or updated where the account already holds it, with the
//! overrides the request asked for applied to the configuration first and every ARN of the
//! exporting account rewritten to the importing one — and `DescribeAssetBundleImportJob`
//! answers from that stored record: the status the clock has made due, the source the job was
//! started from, the choices it was started with and what it could not import.** An asset the
//! job could not import is an error of the JOB and settles it in a failed status, whose asset
//! changes are undone only when the request asked for `ROLLBACK`; the id is unique only while
//! the job runs, and an account runs at most the documented number of jobs at once.
//!
//! The rows vary what the rule generalises over: the account imported into (another one, and
//! the one the bundle came from, so the same file both creates and updates), the id prefix
//! every asset is imported under, the names, grants and tags the overrides replace, the kind
//! of asset imported (data source, data set, theme, folder, nested folder, dashboard, refresh
//! schedule), and where the file came from — the request's own body or an object staged in
//! Amazon S3.
//!
//! It lives beside the router's suites because that is the target this crate adds a suite to
//! without touching a service crate's declaration list, it drives the emulator as it is
//! ASSEMBLED, which is the wire path a client takes, and the `S3Uri` half of the rule needs
//! Amazon S3 beside QuickSight.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_quicksight_quicksight_20180401::state as qs_state;

/// The status QuickSight answers an accepted import job with: the import is asynchronous
/// work, so the start reports that the request was accepted and the job is polled for its
/// outcome.
const ACCEPTED: u16 = 202;

/// The account the bundle is exported from.
const ACCOUNT: &str = "000000000000";

/// A second, unrelated 12-digit account id: the one most rows import into.
const OTHER_ACCOUNT: &str = "210987654321";

/// The Region the test client signs for; it is the Region in every ARN below.
const REGION: &str = "us-west-2";

/// The data source the fixture data set reads.
const DATA_SOURCE_ID: &str = "orders-src";
/// The data set the dashboard and the refresh schedule hang on.
const DATA_SET_ID: &str = "orders";
/// The theme the dashboard names.
const THEME_ID: &str = "midnight-theme";
/// The dashboard the bundle carries.
const DASHBOARD_ID: &str = "sales";
/// The folder the dashboard is a member of.
const FOLDER_ID: &str = "reports";
/// The folder nested inside [`FOLDER_ID`].
const SUBFOLDER_ID: &str = "reports-archive";
/// The refresh schedule on the fixture data set.
const SCHEDULE_ID: &str = "nightly";

/// The display name the fixture data set is created with.
const DATA_SET_NAME: &str = "Orders";
/// The display name the fixture data source is created with.
const DATA_SOURCE_NAME: &str = "Orders warehouse";
/// The display name the fixture theme is created with.
const THEME_NAME: &str = "Midnight";
/// The display name the fixture dashboard is created with.
const DASHBOARD_NAME: &str = "Sales";

/// The emulator as it is assembled, on one engine, and that engine — so a case can also read
/// and age the store the handlers wrote to.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(Arc::clone(&engine));
    // These cases are about the handlers, not about signature verification; the credential
    // scope is still what routes the request.
    router.set_request_authentication(false);
    (router, engine)
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what
/// routes the request.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDQUICKSIGHT/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// Dispatch one request signed for `quicksight` in [`REGION`], and answer its status and
/// parsed JSON body.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = match body {
        Some(value) => bytes::Bytes::from(serde_json::to_vec(value).expect("a JSON body")),
        None => bytes::Bytes::new(),
    };
    let (status, _media_type, raw) = fetch(
        router,
        method,
        &format!("https://quicksight.{REGION}.amazonaws.com{path}"),
        payload,
        Some("quicksight"),
    )
    .await;
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    (status, parsed)
}

/// Dispatch one request to the absolute `url`, and answer its status, its `content-type` and
/// its raw body — what a plain HTTP client following a pre-signed URL sees.
async fn fetch(
    router: &MultiServiceRouter,
    method: &str,
    url: &str,
    body: bytes::Bytes,
    signed_for: Option<&str>,
) -> (u16, String, bytes::Bytes) {
    let host = url
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .unwrap_or_default()
        .to_string();
    let mut builder = http::Request::builder()
        .method(method)
        .uri(url)
        .header("host", host);
    if let Some(service) = signed_for {
        builder = builder.header("authorization", authorization(service));
    }
    if !body.is_empty() {
        // A QuickSight call carries a JSON document; an object staged in Amazon S3 carries
        // the file's own bytes.
        let media_type = if signed_for == Some("s3") {
            "application/octet-stream"
        } else {
            "application/json"
        };
        builder = builder.header("content-type", media_type);
    }
    let request = builder.body(body).expect("a well-formed test request");
    let response = Box::pin(router.dispatch(request)).await;
    let status = response.status().as_u16();
    let media_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    (status, media_type, response.into_body())
}

/// The error shape a refusal body names.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

fn quicksight_arn(account: &str, resource: &str) -> String {
    format!("arn:aws:quicksight:{REGION}:{account}:{resource}")
}

fn import_job_arn(account: &str, job_id: &str) -> String {
    quicksight_arn(account, &format!("asset-bundle-import-job/{job_id}"))
}

fn data_set_arn(account: &str, data_set_id: &str) -> String {
    quicksight_arn(account, &format!("dataset/{data_set_id}"))
}

fn data_source_arn(account: &str, data_source_id: &str) -> String {
    quicksight_arn(account, &format!("datasource/{data_source_id}"))
}

fn theme_arn(account: &str, theme_id: &str) -> String {
    quicksight_arn(account, &format!("theme/{theme_id}"))
}

fn dashboard_arn(account: &str, dashboard_id: &str) -> String {
    quicksight_arn(account, &format!("dashboard/{dashboard_id}"))
}

fn folder_arn(account: &str, folder_id: &str) -> String {
    quicksight_arn(account, &format!("folder/{folder_id}"))
}

fn refresh_schedule_arn(account: &str, data_set_id: &str, schedule_id: &str) -> String {
    quicksight_arn(
        account,
        &format!("dataset/{data_set_id}/refresh-schedule/{schedule_id}"),
    )
}

async fn start_import(router: &MultiServiceRouter, account: &str, body: &Value) -> (u16, Value) {
    call(
        router,
        "POST",
        &format!("/accounts/{account}/asset-bundle-import-jobs/import"),
        Some(body),
    )
    .await
}

async fn describe_import(
    router: &MultiServiceRouter,
    account: &str,
    job_id: &str,
) -> (u16, Value) {
    call(
        router,
        "GET",
        &format!("/accounts/{account}/asset-bundle-import-jobs/{job_id}"),
        None,
    )
    .await
}

/// The body of one import started from the file `bundle`: the two members every case carries.
///
/// `Body` is a blob, so it travels base64-encoded, which is what the member documents ("the
/// bytes of the base64 encoded asset bundle import zip file").
fn import_body(job_id: &str, bundle: &[u8]) -> Value {
    json!({
        "AssetBundleImportJobId": job_id,
        "AssetBundleImportSource": { "Body": aws_smithy_types::base64::encode(bundle) },
    })
}

/// Bring the run and the completion the clock owes the import job `(account, job_id)`
/// forward, and with them the creation of every asset that job imported into `account`, so a
/// case can observe the terminal statuses without waiting for the span.
fn settle_job(engine: &engine::InMemoryEngine, account: &str, job_id: &str) {
    let state = qs_state::service_state(engine).expect("the QuickSight store");
    let mut store = state.lock();
    let past = SystemTime::now() - Duration::from_millis(1);
    let record = store
        .asset_bundle_import_jobs
        .get_mut(&(account.to_string(), job_id.to_string()))
        .unwrap_or_else(|| panic!("case {job_id:?}: the started job is not stored"));
    record.starts_at = past;
    record.completes_at = past;

    for ((owner, _), data_source) in store.data_sources.iter_mut() {
        if owner == account {
            data_source.status_settles_at = past;
        }
    }
    for ((owner, _), theme) in store.themes.iter_mut() {
        if owner == account {
            for version in &mut theme.versions {
                version.creation_settles_at = past;
            }
        }
    }
    for ((owner, _), dashboard) in store.dashboards.iter_mut() {
        if owner == account {
            for version in &mut dashboard.versions {
                version.creation_settles_at = past;
            }
        }
    }
}

/// Create every asset the bundle carries — a data source, the data set that reads it, a
/// theme, a dashboard that declares both, a folder holding that dashboard, a folder nested
/// in it and a refresh schedule on the data set — in `account`.
async fn asset_fixtures(router: &MultiServiceRouter, account: &str) {
    let (status, body) = call(
        router,
        "POST",
        &format!("/accounts/{account}/data-sources"),
        Some(&json!({
            "DataSourceId": DATA_SOURCE_ID,
            "Name": DATA_SOURCE_NAME,
            "Type": "ATHENA",
            "Permissions": [{
                "Principal": quicksight_arn(account, "user/default/analyst"),
                "Actions": ["quicksight:DescribeDataSource"],
            }],
            "Tags": [{ "Key": "team", "Value": "sales" }],
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "fixture data source: expected 202, got {status} with {body}"
    );

    let (status, body) = call(
        router,
        "POST",
        &format!("/accounts/{account}/data-sets"),
        Some(&json!({
            "DataSetId": DATA_SET_ID,
            "Name": DATA_SET_NAME,
            "ImportMode": "SPICE",
            "PhysicalTableMap": {
                "orders-table": {
                    "RelationalTable": {
                        "DataSourceArn": data_source_arn(account, DATA_SOURCE_ID),
                        "Schema": "public",
                        "Name": "orders",
                        "InputColumns": [
                            { "Name": "order_id", "Type": "INTEGER" },
                            { "Name": "revenue", "Type": "DECIMAL" },
                        ],
                    }
                }
            },
            "Permissions": [{
                "Principal": quicksight_arn(account, "user/default/analyst"),
                "Actions": ["quicksight:DescribeDataSet"],
            }],
            "Tags": [{ "Key": "team", "Value": "sales" }],
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "fixture data set: expected 200, got {status} with {body}"
    );

    let (status, body) = call(
        router,
        "POST",
        &format!("/accounts/{account}/themes/{THEME_ID}"),
        Some(&json!({
            "Name": THEME_NAME,
            "BaseThemeId": "MIDNIGHT",
            "Configuration": { "DataColorPalette": { "Colors": ["#37BFF5"] } },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "fixture theme: expected 200, got {status} with {body}"
    );

    let (status, body) = call(
        router,
        "POST",
        &format!("/accounts/{account}/dashboards/{DASHBOARD_ID}"),
        Some(&json!({
            "Name": DASHBOARD_NAME,
            "ThemeArn": theme_arn(account, THEME_ID),
            "Definition": {
                "DataSetIdentifierDeclarations": [
                    { "Identifier": "orders", "DataSetArn": data_set_arn(account, DATA_SET_ID) },
                ],
                "Sheets": [{ "SheetId": "sheet-1", "Name": "Overview" }],
            },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "fixture dashboard: expected 200, got {status} with {body}"
    );

    for (folder_id, parent) in [(FOLDER_ID, None), (SUBFOLDER_ID, Some(FOLDER_ID))] {
        let mut folder = json!({ "Name": folder_id });
        if let Some(parent) = parent {
            folder["ParentFolderArn"] = json!(folder_arn(account, parent));
        }
        let (status, body) = call(
            router,
            "POST",
            &format!("/accounts/{account}/folders/{folder_id}"),
            Some(&folder),
        )
        .await;
        assert_eq!(
            status, 200,
            "fixture folder {folder_id}: expected 200, got {status} with {body}"
        );
    }

    let (status, body) = call(
        router,
        "PUT",
        &format!("/accounts/{account}/folders/{FOLDER_ID}/members/DASHBOARD/{DASHBOARD_ID}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "fixture folder membership: expected 200, got {status} with {body}"
    );

    let (status, body) = call(
        router,
        "POST",
        &format!("/accounts/{account}/data-sets/{DATA_SET_ID}/refresh-schedules"),
        Some(&json!({
            "Schedule": {
                "ScheduleId": SCHEDULE_ID,
                "RefreshType": "FULL_REFRESH",
                "ScheduleFrequency": { "Interval": "DAILY", "TimeOfTheDay": "03:00" },
            }
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "fixture refresh schedule: expected 200, got {status} with {body}"
    );
}

/// Export `resource_arns` out of [`ACCOUNT`] as a `QUICKSIGHT_JSON` bundle and answer the
/// bytes this emulator serves for it — the file every import below is given.
async fn exported_bundle(
    router: &MultiServiceRouter,
    engine: &engine::InMemoryEngine,
    job_id: &str,
    resource_arns: &[String],
) -> bytes::Bytes {
    let (status, body) = call(
        router,
        "POST",
        &format!("/accounts/{ACCOUNT}/asset-bundle-export-jobs/export"),
        Some(&json!({
            "AssetBundleExportJobId": job_id,
            "ResourceArns": resource_arns,
            "ExportFormat": "QUICKSIGHT_JSON",
            "IncludeAllDependencies": true,
            "IncludePermissions": true,
            "IncludeTags": true,
            "IncludeFolderMemberships": true,
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "fixture export {job_id}: expected 200, got {status} with {body}"
    );

    {
        let state = qs_state::service_state(engine).expect("the QuickSight store");
        let mut store = state.lock();
        let record = store
            .asset_bundle_export_jobs
            .get_mut(&(ACCOUNT.to_string(), job_id.to_string()))
            .expect("the export job is stored");
        let past = SystemTime::now() - Duration::from_millis(1);
        record.starts_at = past;
        record.completes_at = past;
    }

    let (status, body) = call(
        router,
        "GET",
        &format!("/accounts/{ACCOUNT}/asset-bundle-export-jobs/{job_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "fixture export read {job_id}: expected 200, got {status} with {body}"
    );
    let download_url = body["DownloadUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("fixture export {job_id}: no DownloadUrl: {body}"))
        .to_string();
    let (status, _media_type, bundle) = fetch(
        router,
        "GET",
        &download_url,
        bytes::Bytes::new(),
        Some("quicksight"),
    )
    .await;
    assert_eq!(
        status, 200,
        "fixture export download {job_id}: expected 200, got {status}"
    );
    assert!(
        bundle.starts_with(b"PK\x03\x04"),
        "fixture export {job_id}: the bundle must be a zip archive"
    );
    bundle
}

/// The whole fixture bundle: every kind of asset this store holds, with the dependencies,
/// grants, tags and folder memberships of each.
async fn whole_bundle(
    router: &MultiServiceRouter,
    engine: &engine::InMemoryEngine,
) -> bytes::Bytes {
    asset_fixtures(router, ACCOUNT).await;
    exported_bundle(
        router,
        engine,
        "export-everything",
        &[
            dashboard_arn(ACCOUNT, DASHBOARD_ID),
            folder_arn(ACCOUNT, FOLDER_ID),
            folder_arn(ACCOUNT, SUBFOLDER_ID),
            refresh_schedule_arn(ACCOUNT, DATA_SET_ID, SCHEDULE_ID),
        ],
    )
    .await
}

/// One row of the import table: which account the file is imported into, under which
/// overrides, and what the account must then hold.
struct Row {
    case: &'static str,
    job_id: &'static str,
    target: &'static str,
    /// The optional members the request carries beside the two every row carries.
    options: Value,
    /// The prefix every imported asset's id carries.
    prefix: &'static str,
    /// The name the imported data set must read back with.
    data_set_name: &'static str,
    /// The version number the imported theme and dashboard must report: a new asset starts
    /// at 1, and an import over an asset the account already holds appends.
    version_number: i64,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "into another account, as the bundle carried it",
            job_id: "import-plain",
            target: OTHER_ACCOUNT,
            options: json!({}),
            prefix: "",
            data_set_name: DATA_SET_NAME,
            version_number: 1,
        },
        Row {
            case: "into the account the bundle came from, which updates every asset",
            job_id: "import_same_account",
            target: ACCOUNT,
            options: json!({}),
            prefix: "",
            data_set_name: DATA_SET_NAME,
            version_number: 2,
        },
        Row {
            case: "under a prefix for every resource id",
            job_id: "i",
            target: OTHER_ACCOUNT,
            options: json!({
                "OverrideParameters": {
                    "ResourceIdOverrideConfiguration": { "PrefixForAllResources": "copy-" }
                }
            }),
            prefix: "copy-",
            data_set_name: DATA_SET_NAME,
            version_number: 1,
        },
        Row {
            case: "with the overrides the request applies before the import",
            job_id: "import-overridden",
            target: OTHER_ACCOUNT,
            options: json!({
                "FailureAction": "DO_NOTHING",
                "OverrideParameters": {
                    "DataSets": [{ "DataSetId": DATA_SET_ID, "Name": "Renamed orders" }]
                },
                "OverrideTags": {
                    "DataSets": [{ "DataSetIds": ["*"], "Tags": [{ "Key": "owner", "Value": "finance" }] }]
                },
                "OverridePermissions": {
                    "DataSets": [{
                        "DataSetIds": [DATA_SET_ID],
                        "Permissions": {
                            "Principals": ["arn:aws:quicksight:us-west-2:210987654321:user/default/auditor"],
                            "Actions": ["quicksight:DescribeDataSet", "quicksight:ListIngestions"],
                        },
                    }]
                },
                "OverrideValidationStrategy": { "StrictModeForAllResources": true },
            }),
            prefix: "",
            data_set_name: "Renamed orders",
            version_number: 1,
        },
    ]
}

impl Row {
    /// The body this row submits: the members every row carries, with its own options over
    /// them.
    fn body(&self, bundle: &[u8]) -> Value {
        let mut body = import_body(self.job_id, bundle);
        for (member, value) in self.options.as_object().expect("an options object") {
            body[member] = value.clone();
        }
        body
    }

    /// The id the asset `id` of the bundle is imported under.
    fn id(&self, id: &str) -> String {
        format!("{}{id}", self.prefix)
    }
}

#[tokio::test]
async fn start_imports_every_asset_the_bundle_carries_and_describe_reports_the_job() {
    for row in rows() {
        let case = row.case;
        let (router, engine) = emulator();
        let bundle = whole_bundle(&router, &engine).await;

        let (status, body) = start_import(&router, row.target, &row.body(&bundle)).await;
        assert_eq!(
            status, ACCEPTED,
            "case {case:?}: start expected {ACCEPTED}, got {status} with {body}"
        );
        assert_eq!(
            body["Arn"],
            json!(import_job_arn(row.target, row.job_id)),
            "case {case:?}: start reported the wrong job Arn: {body}"
        );
        assert_eq!(
            body["AssetBundleImportJobId"],
            json!(row.job_id),
            "case {case:?}: start reported the wrong job id: {body}"
        );
        assert!(
            body["RequestId"].as_str().is_some_and(|id| !id.is_empty()),
            "case {case:?}: start reported no RequestId: {body}"
        );

        // The read before the span is up reports the job as queued, with the source it was
        // started from and no outcome yet.
        let (status, body) = describe_import(&router, row.target, row.job_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: describe expected 200, got {status} with {body}"
        );
        assert_eq!(
            body["JobStatus"],
            json!("QUEUED_FOR_IMMEDIATE_EXECUTION"),
            "case {case:?}: a job whose run is not due yet is queued: {body}"
        );
        assert_eq!(
            body["Arn"],
            json!(import_job_arn(row.target, row.job_id)),
            "case {case:?}: describe reported the wrong job Arn: {body}"
        );
        assert_eq!(
            body["AwsAccountId"],
            json!(row.target),
            "case {case:?}: describe reported the wrong account: {body}"
        );
        assert_eq!(
            body["Errors"],
            Value::Null,
            "case {case:?}: a job still in flight reports no error: {body}"
        );
        assert_eq!(
            body["FailureAction"],
            json!(row
                .options
                .get("FailureAction")
                .and_then(Value::as_str)
                .unwrap_or("ROLLBACK")),
            "case {case:?}: describe must report the failure action in force: {body}"
        );
        for member in [
            "OverrideParameters",
            "OverridePermissions",
            "OverrideTags",
            "OverrideValidationStrategy",
        ] {
            assert_eq!(
                body[member],
                row.options.get(member).cloned().unwrap_or(Value::Null),
                "case {case:?}: describe must report the {member} it was given: {body}"
            );
        }
        assert!(
            body["CreatedTime"].is_number(),
            "case {case:?}: describe reported no CreatedTime: {body}"
        );
        assert_eq!(
            body["AssetBundleImportSource"]["S3Uri"],
            Value::Null,
            "case {case:?}: a job started from a body names no S3Uri: {body}"
        );

        // The source a body-started job reports is an address this emulator serves that very
        // file at.
        let source_url = body["AssetBundleImportSource"]["Body"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: describe reported no source Body: {body}"))
            .to_string();
        assert!(
            source_url.contains("X-Amz-Signature") && source_url.contains(row.job_id),
            "case {case:?}: the source address must be a pre-signed URL for this job: \
             {source_url}"
        );
        let (status, media_type, served) = fetch(
            &router,
            "GET",
            &source_url,
            bytes::Bytes::new(),
            Some("quicksight"),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the source download expected 200, got {status}"
        );
        assert_eq!(
            media_type, "application/zip",
            "case {case:?}: an asset bundle is served as an archive"
        );
        assert_eq!(
            served, bundle,
            "case {case:?}: the source address must serve the file the start was given"
        );

        // The transitions the clock owes are materialised by time, not by a sleep, and
        // neither span is zero.
        {
            let state = qs_state::service_state(&*engine).expect("the QuickSight store");
            let store = state.lock();
            let record = store
                .asset_bundle_import_job(row.target, row.job_id)
                .unwrap_or_else(|| panic!("case {case:?}: the started job is not stored"));
            let started_at = record.completes_at - qs_state::ASSET_BUNDLE_IMPORT_JOB_SPAN;
            assert_eq!(
                record.job_status_at(started_at),
                "QUEUED_FOR_IMMEDIATE_EXECUTION",
                "case {case:?}: at the starting instant the job is still queued"
            );
            assert_eq!(
                record.job_status_at(record.starts_at),
                "IN_PROGRESS",
                "case {case:?}: once the run is due the job is in progress"
            );
            assert_eq!(
                record.job_status_at(record.completes_at),
                "SUCCESSFUL",
                "case {case:?}: once the completion is due the job has succeeded"
            );
            assert!(
                record.starts_at > started_at && record.completes_at > record.starts_at,
                "case {case:?}: neither transition span may be zero"
            );
        }

        settle_job(&engine, row.target, row.job_id);
        let (status, body) = describe_import(&router, row.target, row.job_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: describe after the span expected 200, got {status} with {body}"
        );
        assert_eq!(
            body["JobStatus"],
            json!("SUCCESSFUL"),
            "case {case:?}: a settled job that imported everything is SUCCESSFUL: {body}"
        );
        assert_eq!(
            body["Errors"],
            Value::Null,
            "case {case:?}: a job that imported everything reports no error: {body}"
        );
        assert_eq!(
            body["RollbackErrors"],
            Value::Null,
            "case {case:?}: a job that did not roll back reports no rollback error: {body}"
        );

        assert_imported_assets(&router, &engine, &row).await;
    }
}

/// Every asset of the bundle, read back through its own `Describe` in the account the job
/// imported into.
async fn assert_imported_assets(
    router: &MultiServiceRouter,
    engine: &engine::InMemoryEngine,
    row: &Row,
) {
    let case = row.case;
    let target = row.target;
    let data_source_id = row.id(DATA_SOURCE_ID);
    let data_set_id = row.id(DATA_SET_ID);
    let theme_id = row.id(THEME_ID);
    let folder_id = row.id(FOLDER_ID);
    let subfolder_id = row.id(SUBFOLDER_ID);
    let dashboard_id = row.id(DASHBOARD_ID);
    let schedule_id = row.id(SCHEDULE_ID);

    let (status, body) = call(
        router,
        "GET",
        &format!("/accounts/{target}/data-sources/{data_source_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the imported data source must read back, got {status} with {body}"
    );
    assert_eq!(
        body["DataSource"]["Arn"],
        json!(data_source_arn(target, &data_source_id)),
        "case {case:?}: an imported asset's ARN addresses the importing account: {body}"
    );
    assert_eq!(
        body["DataSource"]["Name"],
        json!(DATA_SOURCE_NAME),
        "case {case:?}: the imported data source keeps the name the bundle carried: {body}"
    );
    assert_eq!(
        body["DataSource"]["Type"],
        json!("ATHENA"),
        "case {case:?}: the imported data source keeps its type: {body}"
    );

    let (status, body) = call(
        router,
        "GET",
        &format!("/accounts/{target}/data-sets/{data_set_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the imported data set must read back, got {status} with {body}"
    );
    assert_eq!(
        body["DataSet"]["Name"],
        json!(row.data_set_name),
        "case {case:?}: the data set's name is the overridden one where the request named \
         one: {body}"
    );
    assert_eq!(
        body["DataSet"]["ImportMode"],
        json!("SPICE"),
        "case {case:?}: the imported data set keeps its import mode: {body}"
    );
    assert_eq!(
        body["DataSet"]["PhysicalTableMap"]["orders-table"]["RelationalTable"]["DataSourceArn"],
        json!(data_source_arn(target, &data_source_id)),
        "case {case:?}: the table must read the data source this import created: {body}"
    );
    assert_eq!(
        body["DataSet"]["OutputColumns"]
            .as_array()
            .map(Vec::len)
            .unwrap_or_default(),
        2,
        "case {case:?}: the imported data set projects the columns of its tables: {body}"
    );
    assert_eq!(
        body["DataSet"]["ConsumedSpiceCapacityInBytes"],
        json!(0),
        "case {case:?}: nothing has been ingested into an imported data set: {body}"
    );

    let (status, body) = call(
        router,
        "GET",
        &format!("/accounts/{target}/themes/{theme_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the imported theme must read back, got {status} with {body}"
    );
    assert_eq!(
        body["Theme"]["Name"],
        json!(THEME_NAME),
        "case {case:?}: the imported theme keeps its name: {body}"
    );
    assert_eq!(
        body["Theme"]["Version"]["BaseThemeId"],
        json!("MIDNIGHT"),
        "case {case:?}: the imported theme carries the configuration the bundle held: {body}"
    );
    assert_eq!(
        body["Theme"]["Version"]["VersionNumber"],
        json!(row.version_number),
        "case {case:?}: an import over a theme the account holds appends a version: {body}"
    );
    assert_eq!(
        body["Theme"]["Version"]["Status"],
        json!("CREATION_SUCCESSFUL"),
        "case {case:?}: the imported version's creation falls due with its job: {body}"
    );

    for (folder_id, expected_path) in [
        (&folder_id, Vec::new()),
        (&subfolder_id, vec![folder_arn(target, &folder_id)]),
    ] {
        let (status, body) = call(
            router,
            "GET",
            &format!("/accounts/{target}/folders/{folder_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the imported folder {folder_id} must read back, got {status} with \
             {body}"
        );
        assert_eq!(
            body["Folder"]["FolderPath"],
            json!(expected_path),
            "case {case:?}: an imported folder sits under the folder its path names: {body}"
        );
    }

    let (status, body) = call(
        router,
        "GET",
        &format!("/accounts/{target}/dashboards/{dashboard_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the imported dashboard must read back, got {status} with {body}"
    );
    assert_eq!(
        body["Dashboard"]["Name"],
        json!(DASHBOARD_NAME),
        "case {case:?}: the imported dashboard keeps its name: {body}"
    );
    assert_eq!(
        body["Dashboard"]["Version"]["ThemeArn"],
        json!(theme_arn(target, &theme_id)),
        "case {case:?}: the dashboard must name the theme this import created: {body}"
    );
    assert_eq!(
        body["Dashboard"]["Version"]["DataSetArns"],
        json!([data_set_arn(target, &data_set_id)]),
        "case {case:?}: the dashboard must declare the data set this import created: {body}"
    );
    assert_eq!(
        body["Dashboard"]["Version"]["VersionNumber"],
        json!(row.version_number),
        "case {case:?}: an import over a dashboard the account holds appends a version: {body}"
    );

    let (status, body) = call(
        router,
        "GET",
        &format!("/accounts/{target}/data-sets/{data_set_id}/refresh-schedules/{schedule_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the imported refresh schedule must read back, got {status} with {body}"
    );
    assert_eq!(
        body["RefreshSchedule"]["Arn"],
        json!(refresh_schedule_arn(target, &data_set_id, &schedule_id)),
        "case {case:?}: the schedule hangs on the data set this import created: {body}"
    );
    assert_eq!(
        body["RefreshSchedule"]["ScheduleFrequency"]["Interval"],
        json!("DAILY"),
        "case {case:?}: the imported schedule keeps its frequency: {body}"
    );

    // The grants and tags an asset is imported with are the bundle's own, or the ones the
    // overrides named for it.
    let expected_permissions = row
        .options
        .pointer("/OverridePermissions/DataSets/0/Permissions")
        .cloned();
    let expected_tags = row.options.pointer("/OverrideTags/DataSets/0/Tags").cloned();
    let state = qs_state::service_state(engine).expect("the QuickSight store");
    let store = state.lock();
    let record = store
        .data_sets
        .get(&(target.to_string(), data_set_id.clone()))
        .unwrap_or_else(|| panic!("case {case:?}: the imported data set is not stored"));
    match expected_permissions {
        Some(permissions) => {
            let principals = permissions["Principals"]
                .as_array()
                .expect("an array of principals")
                .len();
            assert_eq!(
                record.permissions.len(),
                principals,
                "case {case:?}: one grant per overridden principal, got {:?}",
                record.permissions
            );
            assert_eq!(
                record.permissions[0].actions,
                permissions["Actions"]
                    .as_array()
                    .expect("an array of actions")
                    .iter()
                    .map(|action| action.as_str().unwrap_or_default().to_string())
                    .collect::<Vec<String>>(),
                "case {case:?}: the overridden grant carries the actions it named, got {:?}",
                record.permissions
            );
        }
        None => assert_eq!(
            record
                .permissions
                .first()
                .map(|grant| grant.principal.clone()),
            Some(quicksight_arn(target, "user/default/analyst")),
            "case {case:?}: with no override the bundle's own grants are imported, addressing \
             the importing account, got {:?}",
            record.permissions
        ),
    }
    let expected_tag = match &expected_tags {
        Some(tags) => (
            tags[0]["Key"].as_str().unwrap_or_default().to_string(),
            tags[0]["Value"].as_str().unwrap_or_default().to_string(),
        ),
        None => ("team".to_string(), "sales".to_string()),
    };
    assert_eq!(
        record
            .tags
            .iter()
            .map(|tag| (tag.key.clone(), tag.value.clone()))
            .collect::<Vec<(String, String)>>(),
        vec![expected_tag],
        "case {case:?}: an imported asset carries the tags in force for it"
    );
}

#[tokio::test]
async fn the_job_id_is_unique_only_while_the_job_runs() {
    let (router, engine) = emulator();
    let bundle = whole_bundle(&router, &engine).await;
    let job_id = "import-reused";

    let (status, body) = start_import(&router, OTHER_ACCOUNT, &import_body(job_id, &bundle)).await;
    assert_eq!(
        status, ACCEPTED,
        "the first start expected {ACCEPTED}, got {status} with {body}"
    );

    let (status, body) = start_import(&router, OTHER_ACCOUNT, &import_body(job_id, &bundle)).await;
    assert_eq!(
        status, 409,
        "a second job under a running id expected 409, got {status} with {body}"
    );
    assert_eq!(
        error_code(&body),
        "ConflictException",
        "the refusal must be the modelled one: {body}"
    );
    assert_eq!(
        body["Message"],
        json!(format!(
            "Existing export job (ARN: {}) running (JobStatus: \
             QUEUED_FOR_IMMEDIATE_EXECUTION)",
            import_job_arn(OTHER_ACCOUNT, job_id)
        )),
        "the conflict must name the running job and the status that forbids the start: {body}"
    );

    // Once that job has finished its id may be reused, and the job the second start records
    // is the one every later read reports.
    settle_job(&engine, OTHER_ACCOUNT, job_id);
    let smaller = exported_bundle(
        &router,
        &engine,
        "export-theme-only",
        &[theme_arn(ACCOUNT, THEME_ID)],
    )
    .await;
    let mut body = import_body(job_id, &smaller);
    body["FailureAction"] = json!("DO_NOTHING");
    let (status, answer) = start_import(&router, OTHER_ACCOUNT, &body).await;
    assert_eq!(
        status, ACCEPTED,
        "a completed id may be reused, got {status} with {answer}"
    );
    let (status, answer) = describe_import(&router, OTHER_ACCOUNT, job_id).await;
    assert_eq!(status, 200, "describe expected 200, got {status} with {answer}");
    assert_eq!(
        answer["FailureAction"],
        json!("DO_NOTHING"),
        "the reused id now names the job the second start recorded: {answer}"
    );
    assert_eq!(
        answer["JobStatus"],
        json!("QUEUED_FOR_IMMEDIATE_EXECUTION"),
        "the job the second start recorded has its own span to run: {answer}"
    );
}

#[tokio::test]
async fn an_account_runs_at_most_the_documented_number_of_jobs_at_once() {
    let (router, engine) = emulator();
    let bundle = whole_bundle(&router, &engine).await;
    let allowance = qs_state::MAX_CONCURRENT_ASSET_BUNDLE_IMPORT_JOBS;

    for ordinal in 0..allowance {
        let job_id = format!("import-{ordinal}");
        let (status, body) =
            start_import(&router, OTHER_ACCOUNT, &import_body(&job_id, &bundle)).await;
        assert_eq!(
            status, ACCEPTED,
            "job {ordinal} is within the allowance, got {status} with {body}"
        );
    }

    let (status, body) =
        start_import(&router, OTHER_ACCOUNT, &import_body("import-over", &bundle)).await;
    assert_eq!(
        status, 409,
        "the job past the allowance expected 409, got {status} with {body}"
    );
    assert_eq!(
        error_code(&body),
        "LimitExceededException",
        "the refusal must be the modelled one: {body}"
    );
    assert_eq!(
        body["Message"],
        json!(format!(
            "Reached max limit of {allowance} concurrent asset bundle import jobs for account \
             {OTHER_ACCOUNT}"
        )),
        "the refusal must name the allowance and the account that ran out of it: {body}"
    );

    // Another account's jobs are counted apart, and a job that finished frees its place.
    let (status, body) = start_import(
        &router,
        "333333333333",
        &import_body("import-other-account", &bundle),
    )
    .await;
    assert_eq!(
        status, ACCEPTED,
        "the allowance is per account, got {status} with {body}"
    );
    settle_job(&engine, OTHER_ACCOUNT, "import-0");
    let (status, body) =
        start_import(&router, OTHER_ACCOUNT, &import_body("import-after", &bundle)).await;
    assert_eq!(
        status, ACCEPTED,
        "a finished job frees its place in the allowance, got {status} with {body}"
    );
}

#[tokio::test]
async fn a_failed_import_undoes_its_asset_changes_only_where_the_request_asked_for_it() {
    // (case, the failure action the request states, the status the job settles in, whether
    // the asset the job did import stays)
    let rows: [(&str, Option<&str>, &str, bool); 3] = [
        (
            "a request that states no failure action",
            None,
            "FAILED_ROLLBACK_COMPLETED",
            false,
        ),
        (
            "a request that asks for a rollback",
            Some("ROLLBACK"),
            "FAILED_ROLLBACK_COMPLETED",
            false,
        ),
        (
            "a request that asks for nothing to be undone",
            Some("DO_NOTHING"),
            "FAILED",
            true,
        ),
    ];

    for (case, failure_action, expected_status, theme_stays) in rows {
        let (router, engine) = emulator();
        asset_fixtures(&router, ACCOUNT).await;
        // A bundle whose data set reaches a data source nothing exports: the theme imports,
        // and the data set cannot, so the job fails with one asset already written.
        let bundle = {
            let (status, body) = call(
                &router,
                "POST",
                &format!("/accounts/{ACCOUNT}/asset-bundle-export-jobs/export"),
                Some(&json!({
                    "AssetBundleExportJobId": "export-partial",
                    "ResourceArns": [
                        theme_arn(ACCOUNT, THEME_ID),
                        data_set_arn(ACCOUNT, DATA_SET_ID),
                    ],
                    "ExportFormat": "QUICKSIGHT_JSON",
                })),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the partial export expected 200, got {status} with {body}"
            );
            {
                let state = qs_state::service_state(&*engine).expect("the QuickSight store");
                let mut store = state.lock();
                let record = store
                    .asset_bundle_export_jobs
                    .get_mut(&(ACCOUNT.to_string(), "export-partial".to_string()))
                    .expect("the export job is stored");
                let past = SystemTime::now() - Duration::from_millis(1);
                record.starts_at = past;
                record.completes_at = past;
            }
            let (_status, body) = call(
                &router,
                "GET",
                &format!("/accounts/{ACCOUNT}/asset-bundle-export-jobs/export-partial"),
                None,
            )
            .await;
            let url = body["DownloadUrl"].as_str().expect("a download URL").to_string();
            let (_status, _media_type, bundle) = fetch(
                &router,
                "GET",
                &url,
                bytes::Bytes::new(),
                Some("quicksight"),
            )
            .await;
            bundle
        };

        let job_id = "import-partial";
        let mut body = import_body(job_id, &bundle);
        if let Some(failure_action) = failure_action {
            body["FailureAction"] = json!(failure_action);
        }
        let (status, answer) = start_import(&router, OTHER_ACCOUNT, &body).await;
        assert_eq!(
            status, ACCEPTED,
            "case {case:?}: a job whose file has an unimportable asset is still started, got \
             {status} with {answer}"
        );

        settle_job(&engine, OTHER_ACCOUNT, job_id);
        let (status, answer) = describe_import(&router, OTHER_ACCOUNT, job_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: describe expected 200, got {status} with {answer}"
        );
        assert_eq!(
            answer["JobStatus"],
            json!(expected_status),
            "case {case:?}: expected {expected_status}, got {answer}"
        );
        let errors = answer["Errors"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            errors.len(),
            1,
            "case {case:?}: the job must report the one asset it could not import: {answer}"
        );
        assert_eq!(
            errors[0]["Type"],
            json!("ResourceNotFound"),
            "case {case:?}: a dependency the account does not hold is a not-found error: \
             {answer}"
        );
        assert_eq!(
            errors[0]["Arn"],
            json!(data_set_arn(OTHER_ACCOUNT, DATA_SET_ID)),
            "case {case:?}: the error must name the resource whose import failed: {answer}"
        );
        assert_eq!(
            answer["RollbackErrors"],
            Value::Null,
            "case {case:?}: undoing a stored record cannot fail, so no rollback error is \
             reported: {answer}"
        );

        let (status, read) = call(
            &router,
            "GET",
            &format!("/accounts/{OTHER_ACCOUNT}/themes/{THEME_ID}"),
            None,
        )
        .await;
        let expected = if theme_stays { 200 } else { 404 };
        assert_eq!(
            status, expected,
            "case {case:?}: the asset the failed job imported expected {expected}, got {status} \
             with {read}"
        );
        let (status, read) = call(
            &router,
            "GET",
            &format!("/accounts/{OTHER_ACCOUNT}/data-sets/{DATA_SET_ID}"),
            None,
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?}: the asset the job could not import is not there, got {status} with \
             {read}"
        );
    }
}

#[tokio::test]
async fn a_source_that_names_no_one_file_is_refused() {
    let (router, _engine) = emulator();
    let expected_message =
        "Invalid AssetBundleImportSource. Exactly one of Body and S3Uri must name the asset \
         bundle file to import";
    // (case, the source the request carries)
    let rows: [(&str, Value); 2] = [
        ("a source that states neither member", json!({})),
        (
            "a source that states both",
            json!({
                "Body": aws_smithy_types::base64::encode(b"PK\x03\x04"),
                "S3Uri": "s3://bundles/everything.qs",
            }),
        ),
    ];
    for (case, source) in rows {
        let (status, body) = start_import(
            &router,
            ACCOUNT,
            &json!({
                "AssetBundleImportJobId": "import-no-source",
                "AssetBundleImportSource": source,
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "InvalidParameterValueException",
            "case {case:?}: the refusal must be the modelled one: {body}"
        );
        assert_eq!(
            body["Message"],
            json!(expected_message),
            "case {case:?}: the refusal must name the member and its rule: {body}"
        );
    }
}

#[tokio::test]
async fn a_file_that_is_not_an_asset_bundle_fails_the_job() {
    let (router, engine) = emulator();
    // (case, the bytes the request carries as its file)
    let rows: [(&str, &[u8]); 3] = [
        ("a file that holds nothing", b""),
        ("a file that is not a zip at all", b"not an asset bundle"),
        (
            "a file that begins like a zip and is truncated",
            b"PK\x03\x04truncated",
        ),
    ];
    for (ordinal, (case, file)) in rows.into_iter().enumerate() {
        let job_id = format!("import-unreadable-{ordinal}");
        let (status, body) = start_import(&router, ACCOUNT, &import_body(&job_id, file)).await;
        assert_eq!(
            status, ACCEPTED,
            "case {case:?}: the start accepts the job, got {status} with {body}"
        );
        settle_job(&engine, ACCOUNT, &job_id);
        let (status, body) = describe_import(&router, ACCOUNT, &job_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: describe expected 200, got {status} with {body}"
        );
        assert_eq!(
            body["JobStatus"],
            json!("FAILED_ROLLBACK_COMPLETED"),
            "case {case:?}: a job whose file is no bundle fails: {body}"
        );
        assert_eq!(
            body["Errors"][0]["Type"],
            json!("InvalidParameterValue"),
            "case {case:?}: the error must say the file could not be read: {body}"
        );
        assert_eq!(
            body["Errors"][0]["Message"],
            json!("The asset bundle could not be read as a QUICKSIGHT_JSON file"),
            "case {case:?}: the error must state the format the member documents: {body}"
        );
    }
}

#[tokio::test]
async fn a_file_staged_in_amazon_s3_is_imported_from_its_uri() {
    let (router, engine) = emulator();
    let bundle = whole_bundle(&router, &engine).await;
    let bucket = "quicksight-asset-bundles-staged";
    let key = "bundles/everything.qs";
    given_bucket(&router, bucket).await;
    put_object(&router, bucket, key, bundle.clone()).await;

    // (case, the URI the request names, the job's outcome, the error type it reports)
    let rows: [(&str, String, &str, Option<&str>); 4] = [
        (
            "the s3 URI of the staged object",
            format!("s3://{bucket}/{key}"),
            "SUCCESSFUL",
            None,
        ),
        (
            "the HTTPS endpoint URL of the same object",
            format!("https://s3.{REGION}.amazonaws.com/{bucket}/{key}"),
            "SUCCESSFUL",
            None,
        ),
        (
            "a URI naming an object the bucket does not hold",
            format!("s3://{bucket}/bundles/absent.qs"),
            "FAILED_ROLLBACK_COMPLETED",
            Some("ResourceNotFound"),
        ),
        (
            "a URI naming a bucket Amazon S3 does not hold",
            format!("s3://quicksight-no-such-bundle-bucket/{key}"),
            "FAILED_ROLLBACK_COMPLETED",
            Some("ResourceNotFound"),
        ),
    ];

    for (ordinal, (case, s3_uri, expected_status, expected_error)) in rows.into_iter().enumerate() {
        let target = format!("4444444444{ordinal:02}");
        let job_id = "import-from-s3";
        let (status, body) = start_import(
            &router,
            &target,
            &json!({
                "AssetBundleImportJobId": job_id,
                "AssetBundleImportSource": { "S3Uri": s3_uri },
            }),
        )
        .await;
        assert_eq!(
            status, ACCEPTED,
            "case {case:?}: start expected {ACCEPTED}, got {status} with {body}"
        );

        settle_job(&engine, &target, job_id);
        let (status, body) = describe_import(&router, &target, job_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: describe expected 200, got {status} with {body}"
        );
        assert_eq!(
            body["AssetBundleImportSource"]["S3Uri"],
            json!(s3_uri),
            "case {case:?}: a job started from a URI reports that URI: {body}"
        );
        assert_eq!(
            body["AssetBundleImportSource"]["Body"],
            Value::Null,
            "case {case:?}: a job started from a URI reports no body address: {body}"
        );
        assert_eq!(
            body["JobStatus"],
            json!(expected_status),
            "case {case:?}: expected {expected_status}, got {body}"
        );
        match expected_error {
            Some(expected_error) => assert_eq!(
                body["Errors"][0]["Type"],
                json!(expected_error),
                "case {case:?}: the job must report what the object store answered: {body}"
            ),
            None => {
                assert_eq!(
                    body["Errors"],
                    Value::Null,
                    "case {case:?}: a job that imported everything reports no error: {body}"
                );
                let (status, read) = call(
                    &router,
                    "GET",
                    &format!("/accounts/{target}/data-sets/{DATA_SET_ID}"),
                    None,
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: the staged file's assets must read back, got {status} with \
                     {read}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_job_the_account_does_not_hold_is_not_found() {
    let (router, engine) = emulator();
    let bundle = whole_bundle(&router, &engine).await;
    let job_id = "import-keyed";
    let (status, body) = start_import(&router, ACCOUNT, &import_body(job_id, &bundle)).await;
    assert_eq!(
        status, ACCEPTED,
        "start expected {ACCEPTED}, got {status} with {body}"
    );

    // (case, the account the read addresses, the job id it names)
    let rows: [(&str, &str, &str); 2] = [
        ("another account's read of the same id", OTHER_ACCOUNT, job_id),
        ("an id this account never started", ACCOUNT, "import-absent"),
    ];
    for (case, account, id) in rows {
        let (status, body) = describe_import(&router, account, id).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected 404, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: the refusal must be the modelled one: {body}"
        );
        assert_eq!(
            body["Message"],
            json!(format!(
                "AssetBundleImportJob {} is not found",
                import_job_arn(account, id)
            )),
            "case {case:?}: the miss must name the job the read addressed: {body}"
        );
    }
}

#[tokio::test]
async fn an_asset_bundle_in_the_form_an_asset_bundle_file_carries_is_imported() {
    // The form an asset bundle FILE carries: one definition per asset, laid out by the
    // segment its kind's ARN names it by, stating the members a CREATE of that asset takes,
    // each named as the model names it with a lower-case first letter, and the kind of asset
    // it is beside them.
    let target = ACCOUNT;
    let source = OTHER_ACCOUNT;
    let documents: Vec<(String, Value)> = vec![
        (
            format!("datasource/{DATA_SOURCE_ID}.json"),
            json!({
                "resourceType": "datasource",
                "dataSourceId": DATA_SOURCE_ID,
                "name": DATA_SOURCE_NAME,
                "type": "ATHENA",
                "dataSourceParameters": { "athenaParameters": { "workGroup": "primary" } },
                "sslProperties": { "disableSsl": true },
                "permissions": [{
                    "principal": quicksight_arn(source, "user/default/analyst"),
                    "actions": ["quicksight:DescribeDataSource"],
                }],
            }),
        ),
        (
            format!("dataset/{DATA_SET_ID}.json"),
            json!({
                "resourceType": "dataset",
                "dataSetId": DATA_SET_ID,
                "name": DATA_SET_NAME,
                "importMode": "DIRECT_QUERY",
                // The keys of this map are the caller's own names for its tables, so they
                // travel verbatim while the members under them are renamed.
                "physicalTableMap": {
                    "orders-table": {
                        "relationalTable": {
                            "dataSourceArn": data_source_arn(source, DATA_SOURCE_ID),
                            "schema": "public",
                            "name": "orders",
                            "inputColumns": [
                                { "name": "order_id", "type": "INTEGER" },
                                { "name": "revenue", "type": "DECIMAL" },
                            ],
                        }
                    }
                },
                "tags": [{ "Key": "team", "Value": "sales" }],
            }),
        ),
        (
            format!("theme/{THEME_ID}.json"),
            json!({
                "resourceType": "theme",
                "themeId": THEME_ID,
                "name": THEME_NAME,
                // A create states these flat; a read reports them under the theme's version.
                "baseThemeId": "MIDNIGHT",
                "configuration": { "dataColorPalette": { "colors": ["#37BFF5"] } },
                "versionDescription": "the exported version",
            }),
        ),
        (
            format!("folder/{FOLDER_ID}.json"),
            json!({
                "resourceType": "folder",
                "folderId": FOLDER_ID,
                "name": "Reports",
                "folderType": "SHARED",
                "sharingModel": "ACCOUNT",
            }),
        ),
        (
            format!("folder/{SUBFOLDER_ID}.json"),
            json!({
                "resourceType": "folder",
                "folderId": SUBFOLDER_ID,
                "name": "Archive",
                // A create names the folder it is placed under; the import resolves it in
                // the importing account, where this bundle's other folder now lives.
                "parentFolderArn": folder_arn(source, FOLDER_ID),
            }),
        ),
        (
            format!("dashboard/{DASHBOARD_ID}.json"),
            json!({
                "resourceType": "dashboard",
                "dashboardId": DASHBOARD_ID,
                "name": DASHBOARD_NAME,
                "themeArn": theme_arn(source, THEME_ID),
                "definition": {
                    "dataSetIdentifierDeclarations": [
                        { "identifier": "orders", "dataSetArn": data_set_arn(source, DATA_SET_ID) },
                    ],
                    "sheets": [{ "sheetId": "sheet-1", "name": "Overview" }],
                },
            }),
        ),
        (
            format!("refresh-schedule/{DATA_SET_ID}-{SCHEDULE_ID}.json"),
            json!({
                "resourceType": "refresh-schedule",
                "dataSetId": DATA_SET_ID,
                "scheduleId": SCHEDULE_ID,
                "refreshType": "FULL_REFRESH",
                "scheduleFrequency": { "interval": "DAILY", "timeOfTheDay": "03:00" },
            }),
        ),
    ];
    let files: Vec<(String, Vec<u8>)> = documents
        .into_iter()
        .map(|(path, document)| {
            (
                path,
                serde_json::to_vec(&document).expect("a JSON definition"),
            )
        })
        .collect();
    let bundle = qs_state::write_asset_bundle_archive(&files).expect("an asset bundle archive");

    let (router, engine) = emulator();
    let job_id = "import-file-form";
    let (status, body) = start_import(&router, target, &import_body(job_id, &bundle)).await;
    assert_eq!(
        status, ACCEPTED,
        "start expected {ACCEPTED}, got {status} with {body}"
    );
    settle_job(&engine, target, job_id);
    let (status, body) = describe_import(&router, target, job_id).await;
    assert_eq!(status, 200, "describe expected 200, got {status} with {body}");
    assert_eq!(
        body["JobStatus"],
        json!("SUCCESSFUL"),
        "every asset of the file must import: {body}"
    );

    // Each asset reads back in the importing account, with the ARNs of the account the file
    // came from rewritten to it.
    let (status, read) = call(
        &router,
        "GET",
        &format!("/accounts/{target}/data-sets/{DATA_SET_ID}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "the imported data set must read back, got {status} with {read}"
    );
    assert_eq!(
        read["DataSet"]["PhysicalTableMap"]["orders-table"]["RelationalTable"]["DataSourceArn"],
        json!(data_source_arn(target, DATA_SOURCE_ID)),
        "the caller's own map key travels verbatim and the ARN under it is retargeted: {read}"
    );
    assert_eq!(
        read["DataSet"]["ImportMode"],
        json!("DIRECT_QUERY"),
        "the data set keeps the import mode the file stated: {read}"
    );

    let (status, read) = call(
        &router,
        "GET",
        &format!("/accounts/{target}/themes/{THEME_ID}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "the imported theme must read back, got {status} with {read}"
    );
    assert_eq!(
        read["Theme"]["Version"]["BaseThemeId"],
        json!("MIDNIGHT"),
        "a theme's flat configuration lands in the version a read reports: {read}"
    );
    assert_eq!(
        read["Theme"]["Version"]["Configuration"]["DataColorPalette"]["Colors"],
        json!(["#37BFF5"]),
        "every member of the configuration is read, however deep: {read}"
    );
    assert_eq!(
        read["Theme"]["Version"]["Description"],
        json!("the exported version"),
        "the version description a create states is the version's own: {read}"
    );

    let (status, read) = call(
        &router,
        "GET",
        &format!("/accounts/{target}/folders/{SUBFOLDER_ID}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "the imported folder must read back, got {status} with {read}"
    );
    assert_eq!(
        read["Folder"]["FolderPath"],
        json!([folder_arn(target, FOLDER_ID)]),
        "the parent a create names becomes the path a read reports: {read}"
    );

    let (status, read) = call(
        &router,
        "GET",
        &format!("/accounts/{target}/dashboards/{DASHBOARD_ID}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "the imported dashboard must read back, got {status} with {read}"
    );
    assert_eq!(
        read["Dashboard"]["Version"]["ThemeArn"],
        json!(theme_arn(target, THEME_ID)),
        "the theme a create names is the version's own: {read}"
    );
    assert_eq!(
        read["Dashboard"]["Version"]["DataSetArns"],
        json!([data_set_arn(target, DATA_SET_ID)]),
        "the dashboard declares the data set the same file imported: {read}"
    );

    let (status, read) = call(
        &router,
        "GET",
        &format!("/accounts/{target}/data-sets/{DATA_SET_ID}/refresh-schedules/{SCHEDULE_ID}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "the imported refresh schedule must read back, got {status} with {read}"
    );
    assert_eq!(
        read["RefreshSchedule"]["ScheduleFrequency"]["Interval"],
        json!("DAILY"),
        "the schedule keeps the frequency the file stated: {read}"
    );

    let (status, read) = call(
        &router,
        "GET",
        &format!("/accounts/{target}/data-sources/{DATA_SOURCE_ID}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "the imported data source must read back, got {status} with {read}"
    );
    assert_eq!(
        read["DataSource"]["DataSourceParameters"]["AthenaParameters"]["WorkGroup"],
        json!("primary"),
        "the connection the file described is the one the data source holds: {read}"
    );
    assert_eq!(
        read["DataSource"]["SslProperties"]["DisableSsl"],
        json!(true),
        "every member of the connection is read: {read}"
    );

    // The grants a definition states are imported with it, addressing the account the assets
    // now live in.
    let state = qs_state::service_state(&*engine).expect("the QuickSight store");
    let store = state.lock();
    let record = store
        .data_sources
        .get(&(target.to_string(), DATA_SOURCE_ID.to_string()))
        .expect("the imported data source is stored");
    assert_eq!(
        record
            .permissions
            .first()
            .map(|grant| grant.principal.clone()),
        Some(quicksight_arn(target, "user/default/analyst")),
        "a grant names the identity of that name in the importing account, got {:?}",
        record.permissions
    );
}

#[tokio::test]
async fn a_file_asking_for_more_than_one_import_reads_is_bounded_by_the_job() {
    // Every entry the archive holds is charged for the work it costs, whether or not a
    // definition comes out of it, so a file of entries nothing can read stops at the same
    // bound as a file of assets.
    let bound = qs_state::MAX_ASSET_BUNDLE_RESOURCES;
    let files: Vec<(String, Vec<u8>)> = (0..=bound)
        .map(|ordinal| {
            (
                format!("theme/filler-{ordinal}.json"),
                b"{}".to_vec(),
            )
        })
        .collect();
    let bundle = qs_state::write_asset_bundle_archive(&files).expect("an asset bundle archive");

    let (router, engine) = emulator();
    let job_id = "import-oversized";
    let (status, body) = start_import(&router, ACCOUNT, &import_body(job_id, &bundle)).await;
    assert_eq!(
        status, ACCEPTED,
        "start expected {ACCEPTED}, got {status} with {body}"
    );
    settle_job(&engine, ACCOUNT, job_id);
    let (status, body) = describe_import(&router, ACCOUNT, job_id).await;
    assert_eq!(status, 200, "describe expected 200, got {status} with {body}");
    assert_eq!(
        body["JobStatus"],
        json!("FAILED_ROLLBACK_COMPLETED"),
        "a job that could import nothing of its file fails: {body}"
    );
    let errors = body["Errors"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        errors.len(),
        bound + 1,
        "the read must stop at the bound: one error per entry it read, and the one that \
         says it stopped, got {} errors",
        errors.len()
    );
    let bound_reached = json!({
        "Type": "LimitExceeded",
        "Message": format!("An Asset Bundle import job imports at most {bound} resources"),
    });
    assert!(
        errors.contains(&bound_reached),
        "the job must report the allowance its file reached, got {:?}",
        errors.first()
    );
}

/// `PUT /<bucket>` against Amazon S3 — `CreateBucket`.
///
/// The Region-specific endpoint this emulator is reached on requires the bucket's own
/// location to be stated, so the configuration names [`REGION`].
async fn given_bucket(router: &MultiServiceRouter, bucket: &str) {
    let configuration = format!(
        "<CreateBucketConfiguration><LocationConstraint>{REGION}</LocationConstraint>\
         </CreateBucketConfiguration>"
    );
    let (status, _media_type, body) = fetch(
        router,
        "PUT",
        &format!("https://s3.{REGION}.amazonaws.com/{bucket}"),
        bytes::Bytes::from(configuration),
        Some("s3"),
    )
    .await;
    assert_eq!(
        status,
        200,
        "setup CreateBucket({bucket}): expected 200, got {status} with {}",
        String::from_utf8_lossy(&body)
    );
}

/// `PUT /<bucket>/<key>` against Amazon S3 — `PutObject`.
async fn put_object(
    router: &MultiServiceRouter,
    bucket: &str,
    key: &str,
    body: bytes::Bytes,
) {
    let (status, _media_type, answered) = fetch(
        router,
        "PUT",
        &format!("https://s3.{REGION}.amazonaws.com/{bucket}/{key}"),
        body,
        Some("s3"),
    )
    .await;
    assert_eq!(
        status,
        200,
        "setup PutObject({bucket}, {key}): expected 200, got {status} with {}",
        String::from_utf8_lossy(&answered)
    );
}
