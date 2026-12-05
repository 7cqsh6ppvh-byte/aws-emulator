// SPDX-License-Identifier: CC0-1.0

//! QuickSight Asset Bundle export jobs: the start that records one and the read that
//! reports it, over the wire.
//!
//! RULE under test: **an Asset Bundle export job is identified by
//! `(AwsAccountId, AssetBundleExportJobId)`; `StartAssetBundleExportJob` records it with the
//! choices the request submitted and assembles the bundle it hands out from the stored
//! assets the request's ARNs name — their dependencies, their grants, their tags and their
//! folder memberships as the request asked for them — and
//! `DescribeAssetBundleExportJob` answers from that stored record: the status the clock has
//! made due, the choices the job was started with, the errors it collected, and, once the
//! job finished with everything it was asked for, a pre-signed address this emulator serves
//! that bundle at.** An ARN that addresses no asset of the account is the job's own
//! `ResourceNotFound` error and settles it `FAILED`; an ARN outside the grammar the member
//! takes is the call's own `InvalidParameterValueException`; the id is unique only while the
//! job runs, and an account runs at most the documented number of jobs at once.
//!
//! The rows vary what the rule generalises over: the export format, the kind of asset
//! exported (data set, data source, theme, dashboard, folder, refresh schedule), whether
//! dependencies, permissions, tags and folder memberships travel with it, the
//! `IncludeFolderMembers` setting, the form of the job id, and the account.
//!
//! It lives beside the router's suites because that is the target this crate adds a suite to
//! without touching a service crate's declaration list, and it drives the emulator as it is
//! ASSEMBLED, which is the wire path a client takes.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_quicksight_quicksight_20180401::state as qs_state;

/// The account every case uses unless it is about account keying.
const ACCOUNT: &str = "000000000000";

/// A second, unrelated 12-digit account id, for the cases about account keying.
const OTHER_ACCOUNT: &str = "210987654321";

/// The Region the test client signs for; it is the Region in every ARN below.
const REGION: &str = "us-west-2";

/// The data source every fixture data set reads.
const DATA_SOURCE_ID: &str = "orders-src";
/// The data set the dashboard and the refresh schedule hang on.
const DATA_SET_ID: &str = "orders";
/// The theme the dashboard names.
const THEME_ID: &str = "midnight-theme";
/// The dashboard whose dependencies a row exports.
const DASHBOARD_ID: &str = "sales";
/// The folder the dashboard is a member of.
const FOLDER_ID: &str = "reports";
/// The folder nested inside [`FOLDER_ID`], for the recursive member setting.
const SUBFOLDER_ID: &str = "reports-archive";
/// The refresh schedule on the fixture data set.
const SCHEDULE_ID: &str = "nightly";

/// The display name the fixture data set is created with — what a parameterized template
/// defaults its `Name` parameter to.
const DATA_SET_NAME: &str = "Orders";

/// The emulator as it is assembled, on one engine, and that engine — so a case can also
/// read and age the store the handlers wrote to.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(Arc::clone(&engine));
    // These cases are about the handlers, not about signature verification; the credential
    // scope is still what routes the request.
    router.set_request_authentication(false);
    (router, engine)
}

/// Dispatch one request signed for `quicksight` in [`REGION`], and answer its status and
/// parsed JSON body.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let (status, _media_type, raw) = fetch(
        router,
        method,
        &format!("https://quicksight.{REGION}.amazonaws.com{path}"),
        body,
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

/// Dispatch one request to the absolute `url`, and answer its status, its `content-type`
/// and its raw body — what a plain HTTP client following a pre-signed URL sees.
async fn fetch(
    router: &MultiServiceRouter,
    method: &str,
    url: &str,
    body: Option<&Value>,
) -> (u16, String, bytes::Bytes) {
    fetch_as(router, method, url, body, true).await
}

/// [`fetch`], with the choice of sending a credential at all: a fetch that carries none is
/// how a case states that this service's front door, not a path shape, is what admits a
/// download.
async fn fetch_as(
    router: &MultiServiceRouter,
    method: &str,
    url: &str,
    body: Option<&Value>,
    signed: bool,
) -> (u16, String, bytes::Bytes) {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(url)
        .header("host", format!("quicksight.{REGION}.amazonaws.com"));
    if signed {
        builder = builder.header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDQUICKSIGHT/20260101/{REGION}/quicksight/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        );
    }
    let payload = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            bytes::Bytes::from(serde_json::to_vec(value).expect("serialize the request body"))
        }
        None => bytes::Bytes::new(),
    };
    let request = builder.body(payload).expect("a well-formed test request");
    let response = router.dispatch(request).await;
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

fn export_job_arn(account: &str, job_id: &str) -> String {
    quicksight_arn(account, &format!("asset-bundle-export-job/{job_id}"))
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

async fn start_export(
    router: &MultiServiceRouter,
    account: &str,
    body: &Value,
) -> (u16, Value) {
    call(
        router,
        "POST",
        &format!("/accounts/{account}/asset-bundle-export-jobs/export"),
        Some(body),
    )
    .await
}

async fn describe_export(
    router: &MultiServiceRouter,
    account: &str,
    job_id: &str,
) -> (u16, Value) {
    call(
        router,
        "GET",
        &format!("/accounts/{account}/asset-bundle-export-jobs/{job_id}"),
        None,
    )
    .await
}

/// The request body of one export: the members every case carries, so a case states only
/// what it varies.
fn export_body(job_id: &str, resource_arns: &[String], format: &str) -> Value {
    json!({
        "AssetBundleExportJobId": job_id,
        "ResourceArns": resource_arns,
        "ExportFormat": format,
    })
}

/// Bring the run and the completion the clock owes the job `(account, job_id)` forward, so
/// a case can observe the terminal status without waiting for the span.
fn settle_job(engine: &engine::InMemoryEngine, account: &str, job_id: &str) {
    let state = qs_state::service_state(engine).expect("the QuickSight store");
    let mut store = state.lock();
    let record = store
        .asset_bundle_export_jobs
        .get_mut(&(account.to_string(), job_id.to_string()))
        .unwrap_or_else(|| panic!("case {job_id:?}: the started job is not stored"));
    let past = SystemTime::now() - Duration::from_millis(1);
    record.starts_at = past;
    record.completes_at = past;
}

/// Create every asset the rows export: a data source, the data set that reads it, a theme,
/// a dashboard that declares both, a folder holding that dashboard, a folder nested in it
/// and a refresh schedule on the data set.
async fn asset_fixtures(router: &MultiServiceRouter, account: &str) {
    let (status, body) = call(
        router,
        "POST",
        &format!("/accounts/{account}/data-sources"),
        Some(&json!({
            "DataSourceId": DATA_SOURCE_ID,
            "Name": "Orders warehouse",
            "Type": "ATHENA",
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
            "Name": "Midnight",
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
            "Name": "Sales",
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
        "PUT",
        &format!("/accounts/{account}/folders/{SUBFOLDER_ID}/members/DATASET/{DATA_SET_ID}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "fixture subfolder membership: expected 200, got {status} with {body}"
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

/// One row of the start-then-read table.
struct Row {
    case: &'static str,
    job_id: &'static str,
    format: &'static str,
    /// What the request names, built once the fixtures' ARNs are known.
    resource_arns: Vec<String>,
    /// The optional members the request carries beside the three every row carries.
    options: Value,
    /// The archive paths — or, for a CloudFormation export, the logical resource ids — the
    /// bundle must hold, one per asset the job had to reach.
    expected_assets: Vec<&'static str>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one data set, nothing else",
            job_id: "job-dataset",
            format: "QUICKSIGHT_JSON",
            resource_arns: vec![data_set_arn(ACCOUNT, DATA_SET_ID)],
            options: json!({}),
            expected_assets: vec!["dataset/orders.json"],
        },
        Row {
            case: "a data set with its dependencies, grants and tags",
            job_id: "job_dataset_deps",
            format: "QUICKSIGHT_JSON",
            resource_arns: vec![data_set_arn(ACCOUNT, DATA_SET_ID)],
            options: json!({
                "IncludeAllDependencies": true,
                "IncludePermissions": true,
                "IncludeTags": true,
            }),
            expected_assets: vec!["dataset/orders.json", "datasource/orders-src.json"],
        },
        Row {
            case: "a dashboard pulls in the data set, its data source and the theme",
            job_id: "job-dashboard",
            format: "QUICKSIGHT_JSON",
            resource_arns: vec![dashboard_arn(ACCOUNT, DASHBOARD_ID)],
            options: json!({
                "IncludeAllDependencies": true,
                "IncludeFolderMemberships": true,
            }),
            expected_assets: vec![
                "dashboard/sales.json",
                "dataset/orders.json",
                "theme/midnight-theme.json",
                "datasource/orders-src.json",
            ],
        },
        Row {
            case: "a folder with its own members only",
            job_id: "j",
            format: "QUICKSIGHT_JSON",
            resource_arns: vec![folder_arn(ACCOUNT, FOLDER_ID)],
            options: json!({ "IncludeFolderMembers": "ONE_LEVEL" }),
            expected_assets: vec!["folder/reports.json", "dashboard/sales.json"],
        },
        Row {
            case: "a folder recursed into its subfolder's members",
            job_id: "job-folder-recurse",
            format: "QUICKSIGHT_JSON",
            resource_arns: vec![folder_arn(ACCOUNT, FOLDER_ID)],
            options: json!({ "IncludeFolderMembers": "RECURSE" }),
            expected_assets: vec![
                "folder/reports.json",
                "dashboard/sales.json",
                "folder/reports-archive.json",
                "dataset/orders.json",
            ],
        },
        Row {
            case: "a refresh schedule pulls in the data set it refreshes",
            job_id: "job-schedule",
            format: "CLOUDFORMATION_JSON",
            resource_arns: vec![refresh_schedule_arn(ACCOUNT, DATA_SET_ID, SCHEDULE_ID)],
            options: json!({ "IncludeAllDependencies": true }),
            expected_assets: vec![
                "RefreshScheduleordersnightly",
                "DataSetorders",
                // Dependencies are followed transitively: the schedule's data set reads a
                // data source, so that travels with it too.
                "DataSourceorderssrc",
            ],
        },
        Row {
            case: "several ARNs at once, as a CloudFormation template",
            job_id: "job-template",
            format: "CLOUDFORMATION_JSON",
            resource_arns: vec![
                theme_arn(ACCOUNT, THEME_ID),
                data_source_arn(ACCOUNT, DATA_SOURCE_ID),
            ],
            options: json!({
                "IncludePermissions": true,
                "ValidationStrategy": { "StrictModeForAllResources": true },
            }),
            expected_assets: vec!["Thememidnighttheme", "DataSourceorderssrc"],
        },
    ]
}

impl Row {
    /// The body this row submits: the members every row carries, with its own options over
    /// them.
    fn body(&self) -> Value {
        let mut body = export_body(self.job_id, &self.resource_arns, self.format);
        for (member, value) in self.options.as_object().expect("an options object") {
            body[member] = value.clone();
        }
        body
    }

    /// What the read must report for a boolean member: the value the request carried, or
    /// the model's own default for a request that carried none — every one of them is
    /// `@default false`.
    fn flag(&self, member: &str) -> bool {
        self.options
            .get(member)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }
}

#[tokio::test]
async fn start_records_the_job_and_describe_reports_it_with_the_assembled_bundle() {
    let (router, engine) = emulator();
    asset_fixtures(&router, ACCOUNT).await;

    for row in rows() {
        let case = row.case;
        let (status, body) = start_export(&router, ACCOUNT, &row.body()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: start expected 200, got {status} with {body}"
        );
        assert_eq!(
            body["Arn"],
            json!(export_job_arn(ACCOUNT, row.job_id)),
            "case {case:?}: start reported the wrong job Arn: {body}"
        );
        assert_eq!(
            body["AssetBundleExportJobId"],
            json!(row.job_id),
            "case {case:?}: start reported the wrong job id: {body}"
        );
        assert!(
            body["RequestId"].as_str().is_some_and(|id| !id.is_empty()),
            "case {case:?}: start reported no RequestId: {body}"
        );

        // The read before the span is up reports the job as queued, with no address for a
        // bundle nothing may download yet.
        let (status, body) = describe_export(&router, ACCOUNT, row.job_id).await;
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
            body["DownloadUrl"],
            Value::Null,
            "case {case:?}: a job that has not finished has no bundle to download: {body}"
        );
        assert_eq!(
            body["Arn"],
            json!(export_job_arn(ACCOUNT, row.job_id)),
            "case {case:?}: describe reported the wrong job Arn: {body}"
        );
        assert_eq!(
            body["AwsAccountId"],
            json!(ACCOUNT),
            "case {case:?}: describe reported the wrong account: {body}"
        );
        assert_eq!(
            body["ResourceArns"],
            json!(row.resource_arns),
            "case {case:?}: describe must report the ARNs the job was started with: {body}"
        );
        assert_eq!(
            body["ExportFormat"],
            json!(row.format),
            "case {case:?}: describe reported the wrong ExportFormat: {body}"
        );
        for member in [
            "IncludeAllDependencies",
            "IncludePermissions",
            "IncludeTags",
            "IncludeFolderMemberships",
        ] {
            assert_eq!(
                body[member],
                json!(row.flag(member)),
                "case {case:?}: describe reported the wrong {member}: {body}"
            );
        }
        assert_eq!(
            body["IncludeFolderMembers"],
            row.options
                .get("IncludeFolderMembers")
                .cloned()
                .unwrap_or(Value::Null),
            "case {case:?}: describe must report the IncludeFolderMembers it was given: {body}"
        );
        assert_eq!(
            body["ValidationStrategy"],
            row.options
                .get("ValidationStrategy")
                .cloned()
                .unwrap_or(Value::Null),
            "case {case:?}: describe must report the ValidationStrategy it was given: {body}"
        );
        assert_eq!(
            body["Errors"],
            Value::Null,
            "case {case:?}: a job that resolved every ARN reports no error: {body}"
        );
        assert!(
            body["CreatedTime"].is_number(),
            "case {case:?}: describe reported no CreatedTime: {body}"
        );

        // The transitions the clock owes are materialised by time, not by a sleep, and
        // neither span is zero.
        {
            let state = qs_state::service_state(&*engine).expect("the QuickSight store");
            let store = state.lock();
            let record = store
                .asset_bundle_export_job(ACCOUNT, row.job_id)
                .unwrap_or_else(|| panic!("case {case:?}: the started job is not stored"));
            let started_at = record.completes_at - qs_state::ASSET_BUNDLE_EXPORT_JOB_SPAN;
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

        // Once the clock owes the completion, the read reports the outcome and an address
        // for the bundle.
        settle_job(&engine, ACCOUNT, row.job_id);
        let (status, body) = describe_export(&router, ACCOUNT, row.job_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: describe after the span expected 200, got {status} with {body}"
        );
        assert_eq!(
            body["JobStatus"],
            json!("SUCCESSFUL"),
            "case {case:?}: a settled job that resolved every ARN is SUCCESSFUL: {body}"
        );
        let download_url = body["DownloadUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a finished job reports no DownloadUrl: {body}"))
            .to_string();
        assert!(
            download_url.contains("X-Amz-Signature") && download_url.contains(row.job_id),
            "case {case:?}: the download address must be a pre-signed URL for this job: \
             {download_url}"
        );

        // The address leads back to this emulator, which serves the bundle the job
        // assembled out of the stored assets.
        let (status, media_type, bundle) = fetch(&router, "GET", &download_url, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the download expected 200, got {status} for {download_url}"
        );
        assert!(
            !bundle.is_empty(),
            "case {case:?}: the download served an empty bundle"
        );
        if row.format == "CLOUDFORMATION_JSON" {
            assert_eq!(
                media_type, "application/json",
                "case {case:?}: a CloudFormation export is served as JSON"
            );
            let template: Value =
                serde_json::from_slice(&bundle).expect("the template parses as JSON");
            let resources = template["Resources"]
                .as_object()
                .unwrap_or_else(|| panic!("case {case:?}: the template holds no Resources"));
            for logical_id in &row.expected_assets {
                assert!(
                    resources.contains_key(*logical_id),
                    "case {case:?}: the template must carry {logical_id}: {template}"
                );
            }
            assert_eq!(
                resources.len(),
                row.expected_assets.len(),
                "case {case:?}: the template must carry exactly the assets the job reached: \
                 {template}"
            );
        } else {
            assert_eq!(
                media_type, "application/zip",
                "case {case:?}: a QuickSight asset bundle is served as an archive"
            );
            assert!(
                bundle.starts_with(b"PK\x03\x04"),
                "case {case:?}: the bundle must be a zip archive"
            );
            // An archive stores each entry's path verbatim in its header, so the paths it
            // holds are readable without inflating a thing.
            for path in ["manifest.json"]
                .into_iter()
                .chain(row.expected_assets.iter().copied())
            {
                assert!(
                    holds_bytes(&bundle, path.as_bytes()),
                    "case {case:?}: the archive must hold {path}"
                );
            }
        }
    }
}

/// Whether `haystack` holds `needle` anywhere in it.
fn holds_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[tokio::test]
async fn the_bundle_states_what_the_job_was_asked_to_carry() {
    let (router, engine) = emulator();
    default_fixtures(&router).await;

    // Everything optional travels with the data set: its data source, its grants, its tags
    // and the folder it is a member of.
    let body = {
        let mut body = export_body(
            "job-contents",
            &[data_set_arn(ACCOUNT, DATA_SET_ID)],
            "CLOUDFORMATION_JSON",
        );
        body["IncludeAllDependencies"] = json!(true);
        body["IncludePermissions"] = json!(true);
        body["IncludeTags"] = json!(true);
        body["IncludeFolderMemberships"] = json!(true);
        body
    };
    let (status, started) = start_export(&router, ACCOUNT, &body).await;
    assert_eq!(
        status, 200,
        "the contents case: start expected 200, got {status} with {started}"
    );
    settle_job(&engine, ACCOUNT, "job-contents");
    let template = downloaded_template(&router, ACCOUNT, "job-contents").await;

    let data_set = &template["Resources"]["DataSetorders"];
    assert_eq!(
        data_set["Type"],
        json!("AWS::QuickSight::DataSet"),
        "an exported data set is a QuickSight data set resource: {template}"
    );
    let properties = &data_set["Properties"];
    assert_eq!(
        properties["Name"],
        json!(DATA_SET_NAME),
        "the exported data set must carry the name the create stored: {template}"
    );
    assert_eq!(
        properties["DataSetId"],
        json!(DATA_SET_ID),
        "the exported data set must carry its own id: {template}"
    );
    assert_eq!(
        properties["AwsAccountId"],
        json!(ACCOUNT),
        "every exported resource names the account it belongs to: {template}"
    );
    assert_eq!(
        properties["ImportMode"],
        json!("SPICE"),
        "the exported data set must carry the import mode the create stored: {template}"
    );
    assert_eq!(
        properties["PhysicalTableMap"]["orders-table"]["RelationalTable"]["DataSourceArn"],
        json!(data_source_arn(ACCOUNT, DATA_SOURCE_ID)),
        "the exported data set must carry the table the create stored: {template}"
    );
    assert_eq!(
        properties["Permissions"][0]["Principal"],
        json!(quicksight_arn(ACCOUNT, "user/default/analyst")),
        "a job asked for permissions carries the grants on the asset: {template}"
    );
    assert_eq!(
        properties["Tags"][0],
        json!({ "Key": "team", "Value": "sales" }),
        "a job asked for tags carries the asset's tags: {template}"
    );
    assert_eq!(
        properties["FolderArns"],
        json!([folder_arn(ACCOUNT, SUBFOLDER_ID)]),
        "a job asked for folder memberships carries the folders holding the asset: {template}"
    );
    assert!(
        template["Resources"]["DataSourceorderssrc"]["Properties"]["DataSourceId"]
            == json!(DATA_SOURCE_ID),
        "the data source the data set reads travels with it: {template}"
    );

    // The same export without those flags carries the asset alone.
    let (status, started) = start_export(
        &router,
        ACCOUNT,
        &export_body(
            "job-bare",
            &[data_set_arn(ACCOUNT, DATA_SET_ID)],
            "CLOUDFORMATION_JSON",
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "the bare case: start expected 200, got {status} with {started}"
    );
    settle_job(&engine, ACCOUNT, "job-bare");
    let template = downloaded_template(&router, ACCOUNT, "job-bare").await;
    let properties = &template["Resources"]["DataSetorders"]["Properties"];
    for member in ["Permissions", "Tags", "FolderArns"] {
        assert_eq!(
            properties[member],
            Value::Null,
            "a job that asked for no {member} must carry none: {template}"
        );
    }
    assert_eq!(
        template["Resources"].as_object().map(serde_json::Map::len),
        Some(1),
        "a job that asked for no dependencies exports the ARN it was given alone: {template}"
    );
}

/// The fixtures, for the suites that need only the default account's.
async fn default_fixtures(router: &MultiServiceRouter) {
    asset_fixtures(router, ACCOUNT).await;
}

/// The CloudFormation template the finished job `(account, job_id)` hands out, fetched from
/// the address its read reports.
async fn downloaded_template(
    router: &MultiServiceRouter,
    account: &str,
    job_id: &str,
) -> Value {
    let (status, body) = describe_export(router, account, job_id).await;
    assert_eq!(
        status, 200,
        "job {job_id}: describe expected 200, got {status} with {body}"
    );
    let url = body["DownloadUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("job {job_id}: reports no DownloadUrl: {body}"))
        .to_string();
    let (status, _media_type, bundle) = fetch(router, "GET", &url, None).await;
    assert_eq!(status, 200, "job {job_id}: the download expected 200");
    serde_json::from_slice(&bundle).expect("the template parses as JSON")
}

#[tokio::test]
async fn the_override_configuration_parameterizes_the_template() {
    let (router, engine) = emulator();
    default_fixtures(&router).await;

    let mut body = export_body(
        "job-overrides",
        &[data_set_arn(ACCOUNT, DATA_SET_ID)],
        "CLOUDFORMATION_JSON",
    );
    // `Name` is a `DataSet` property the model lists as overridable.
    // Source: smithy_query(query="shape", shape="AssetBundleExportJobDataSetPropertyToOverride").
    body["CloudFormationOverridePropertyConfiguration"] = json!({
        "ResourceIdOverrideConfiguration": { "PrefixForAllResources": true },
        "DataSets": [{
            "Arn": data_set_arn(ACCOUNT, DATA_SET_ID),
            "Properties": ["Name"],
        }],
    });
    let (status, started) = start_export(&router, ACCOUNT, &body).await;
    assert_eq!(
        status, 200,
        "the override case: start expected 200, got {status} with {started}"
    );

    // The read reports the configuration the job was started with, whatever the format.
    let (status, reported) = describe_export(&router, ACCOUNT, "job-overrides").await;
    assert_eq!(status, 200, "the override case: describe expected 200");
    assert_eq!(
        reported["CloudFormationOverridePropertyConfiguration"],
        body["CloudFormationOverridePropertyConfiguration"],
        "describe must report the override configuration it was given: {reported}"
    );

    settle_job(&engine, ACCOUNT, "job-overrides");
    let template = downloaded_template(&router, ACCOUNT, "job-overrides").await;
    assert_eq!(
        template["Parameters"]["DataSetordersName"],
        json!({ "Type": "String", "Default": DATA_SET_NAME }),
        "an overridden property becomes a parameter defaulting to the exported value: \
         {template}"
    );
    assert_eq!(
        template["Resources"]["DataSetorders"]["Properties"]["Name"],
        json!({ "Ref": "DataSetordersName" }),
        "the overridden property must reference that parameter: {template}"
    );
    assert_eq!(
        template["Parameters"]["ResourceIdPrefix"],
        json!({ "Type": "String", "Default": "" }),
        "a prefix for every resource id is asked for as its own parameter: {template}"
    );
    assert_eq!(
        template["Resources"]["DataSetorders"]["Properties"]["DataSetId"],
        json!({ "Fn::Sub": format!("${{ResourceIdPrefix}}{DATA_SET_ID}") }),
        "each exported id must be prefixed with that parameter: {template}"
    );

    // Without the configuration nothing is parameterized.
    let (status, _started) = start_export(
        &router,
        ACCOUNT,
        &export_body(
            "job-no-overrides",
            &[data_set_arn(ACCOUNT, DATA_SET_ID)],
            "CLOUDFORMATION_JSON",
        ),
    )
    .await;
    assert_eq!(status, 200, "the no-override case: start expected 200");
    settle_job(&engine, ACCOUNT, "job-no-overrides");
    let template = downloaded_template(&router, ACCOUNT, "job-no-overrides").await;
    assert_eq!(
        template["Parameters"],
        json!({}),
        "a job that asked for no override generates no parameter: {template}"
    );
    assert_eq!(
        template["Resources"]["DataSetorders"]["Properties"]["Name"],
        json!(DATA_SET_NAME),
        "and states each property as the exported value: {template}"
    );
}

#[tokio::test]
async fn a_job_fails_on_an_arn_that_names_no_asset_of_the_account() {
    let (router, engine) = emulator();
    default_fixtures(&router).await;

    // Each row is an ARN of the account, of a kind an export supports, naming nothing the
    // account holds: an id nobody created, a child of a data set that holds no such child,
    // and a kind this emulator holds none of at all.
    for (case, job_id, arn, kind) in [
        (
            "an id nobody created",
            "miss-dataset",
            data_set_arn(ACCOUNT, "nothing-here"),
            "DataSet",
        ),
        (
            "a schedule the data set does not hold",
            "miss-schedule",
            refresh_schedule_arn(ACCOUNT, DATA_SET_ID, "weekly"),
            "RefreshSchedule",
        ),
        (
            "an analysis, of which this emulator holds none",
            "miss-analysis",
            quicksight_arn(ACCOUNT, "analysis/review"),
            "Analysis",
        ),
    ] {
        let (status, body) = start_export(
            &router,
            ACCOUNT,
            &export_body(job_id, std::slice::from_ref(&arn), "QUICKSIGHT_JSON"),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: an ARN of this account is accepted and the job reports the miss, \
             got {status} with {body}"
        );

        settle_job(&engine, ACCOUNT, job_id);
        let (status, body) = describe_export(&router, ACCOUNT, job_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: describe expected 200, got {status} with {body}"
        );
        assert_eq!(
            body["JobStatus"],
            json!("FAILED"),
            "case {case:?}: a job that could not resolve an ARN has FAILED: {body}"
        );
        assert_eq!(
            body["Errors"],
            json!([{
                "Arn": arn,
                "Type": "ResourceNotFound",
                "Message": format!("{kind} {arn} is not found"),
            }]),
            "case {case:?}: the job must report what it could not export: {body}"
        );
        assert_eq!(
            body["DownloadUrl"],
            Value::Null,
            "case {case:?}: a failed job has no bundle to download: {body}"
        );
    }
}

#[tokio::test]
async fn start_refuses_an_arn_outside_the_grammar_the_member_takes() {
    let (router, _engine) = emulator();
    default_fixtures(&router).await;

    // Each row is an ARN that addresses no asset of the account the export reads from.
    for (case, arn) in [
        ("another account", data_set_arn(OTHER_ACCOUNT, DATA_SET_ID)),
        (
            "another region",
            format!("arn:aws:quicksight:eu-west-1:{ACCOUNT}:dataset/{DATA_SET_ID}"),
        ),
        (
            "another service",
            format!("arn:aws:s3:{REGION}:{ACCOUNT}:dataset/{DATA_SET_ID}"),
        ),
        ("a kind no export bundles", quicksight_arn(ACCOUNT, "user/default/analyst")),
        ("no ARN at all", DATA_SET_ID.to_string()),
        ("an empty resource id", quicksight_arn(ACCOUNT, "dataset/")),
    ] {
        let (status, body) = start_export(
            &router,
            ACCOUNT,
            &export_body("job-refused", std::slice::from_ref(&arn), "QUICKSIGHT_JSON"),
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
            json!(format!(
                "Invalid ResourceArns. Each ARN must address a resource of account {ACCOUNT} \
                 that an Asset Bundle export job supports: {arn}"
            )),
            "case {case:?}: the refusal must name the member, the rule and the value: {body}"
        );

        // A refused call records nothing: the id it named is still free.
        let (status, body) = describe_export(&router, ACCOUNT, "job-refused").await;
        assert_eq!(
            status, 404,
            "case {case:?}: a refused start records no job, got {status} with {body}"
        );
    }
}

#[tokio::test]
async fn the_job_id_is_unique_only_while_the_job_runs() {
    let (router, engine) = emulator();
    default_fixtures(&router).await;
    let job_id = "job-reused";

    let (status, body) = start_export(
        &router,
        ACCOUNT,
        &export_body(job_id, &[data_set_arn(ACCOUNT, DATA_SET_ID)], "QUICKSIGHT_JSON"),
    )
    .await;
    assert_eq!(status, 200, "the first start expected 200, got {status} with {body}");

    let (status, body) = start_export(
        &router,
        ACCOUNT,
        &export_body(job_id, &[theme_arn(ACCOUNT, THEME_ID)], "QUICKSIGHT_JSON"),
    )
    .await;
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
            "AssetBundleExportJob {} is in status QUEUED_FOR_IMMEDIATE_EXECUTION",
            export_job_arn(ACCOUNT, job_id)
        )),
        "the conflict must name the running job and the status that forbids the start: {body}"
    );

    // Once that job has finished its id may be reused, and the job the second start records
    // is the one every later read reports.
    settle_job(&engine, ACCOUNT, job_id);
    let (status, body) = start_export(
        &router,
        ACCOUNT,
        &export_body(job_id, &[theme_arn(ACCOUNT, THEME_ID)], "CLOUDFORMATION_JSON"),
    )
    .await;
    assert_eq!(
        status, 200,
        "a completed id may be reused, got {status} with {body}"
    );
    let (status, body) = describe_export(&router, ACCOUNT, job_id).await;
    assert_eq!(status, 200, "describe expected 200, got {status} with {body}");
    assert_eq!(
        body["ResourceArns"],
        json!([theme_arn(ACCOUNT, THEME_ID)]),
        "the reused id now names the job the second start recorded: {body}"
    );
    assert_eq!(
        body["ExportFormat"],
        json!("CLOUDFORMATION_JSON"),
        "the reused id now names the job the second start recorded: {body}"
    );
    assert_eq!(
        body["JobStatus"],
        json!("QUEUED_FOR_IMMEDIATE_EXECUTION"),
        "the job the second start recorded has its own span to run: {body}"
    );
}

#[tokio::test]
async fn an_account_runs_at_most_the_documented_number_of_jobs_at_once() {
    let (router, engine) = emulator();
    default_fixtures(&router).await;
    let allowance = qs_state::MAX_CONCURRENT_ASSET_BUNDLE_EXPORT_JOBS;

    for ordinal in 0..allowance {
        let job_id = format!("job-{ordinal}");
        let (status, body) = start_export(
            &router,
            ACCOUNT,
            &export_body(
                &job_id,
                &[data_set_arn(ACCOUNT, DATA_SET_ID)],
                "QUICKSIGHT_JSON",
            ),
        )
        .await;
        assert_eq!(
            status, 200,
            "job {ordinal} is within the allowance, got {status} with {body}"
        );
    }

    let (status, body) = start_export(
        &router,
        ACCOUNT,
        &export_body(
            "job-over",
            &[data_set_arn(ACCOUNT, DATA_SET_ID)],
            "QUICKSIGHT_JSON",
        ),
    )
    .await;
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
            "Reached max limit of {allowance} concurrent asset bundle export jobs for account \
             {ACCOUNT}"
        )),
        "the refusal must name the allowance and the account that ran out of it: {body}"
    );

    // Another account's jobs are counted apart, and a job that finished frees its place.
    let (status, body) = start_export(
        &router,
        OTHER_ACCOUNT,
        &export_body(
            "job-other-account",
            &[data_set_arn(OTHER_ACCOUNT, "nothing-here")],
            "QUICKSIGHT_JSON",
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "the allowance is per account, got {status} with {body}"
    );
    settle_job(&engine, ACCOUNT, "job-0");
    let (status, body) = start_export(
        &router,
        ACCOUNT,
        &export_body(
            "job-after",
            &[data_set_arn(ACCOUNT, DATA_SET_ID)],
            "QUICKSIGHT_JSON",
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "a finished job frees its place in the allowance, got {status} with {body}"
    );
}

#[tokio::test]
async fn a_job_is_reached_by_its_account_and_its_id_alone() {
    let (router, engine) = emulator();
    default_fixtures(&router).await;
    let job_id = "job-keyed";

    let (status, body) = start_export(
        &router,
        ACCOUNT,
        &export_body(
            job_id,
            &[data_set_arn(ACCOUNT, DATA_SET_ID)],
            "QUICKSIGHT_JSON",
        ),
    )
    .await;
    assert_eq!(status, 200, "the start expected 200, got {status} with {body}");

    // Another account holds no job under that id, and neither does another id.
    for (case, account, requested) in [
        ("another account", OTHER_ACCOUNT, job_id),
        ("an id nobody started", ACCOUNT, "job-never-started"),
    ] {
        let (status, body) = describe_export(&router, account, requested).await;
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
                "AssetBundleExportJob {} is not found",
                export_job_arn(account, requested)
            )),
            "case {case:?}: the refusal must name the job it looked for: {body}"
        );
    }

    // The bundle is served only at the address the read signed for it: the same path
    // without that signature reaches no bundle, and neither does one presented with no
    // credential at all — this service claims a request by its credential scope, never by
    // the shape of its path.
    settle_job(&engine, ACCOUNT, job_id);
    let bundle_path = format!(
        "https://quicksight.{REGION}.amazonaws.com/quicksight-asset-bundles/{ACCOUNT}/\
         {job_id}.qs"
    );
    for (case, signed) in [("with a credential", true), ("with none", false)] {
        let (status, _media_type, body) =
            fetch_as(&router, "GET", &bundle_path, None, signed).await;
        assert_ne!(
            status, 200,
            "case {case:?}: an unsigned fetch must not be served the bundle, got {}",
            String::from_utf8_lossy(&body)
        );
    }

    // And a signed address for a job this store does not hold reaches no bundle either.
    let (status, body) = describe_export(&router, ACCOUNT, job_id).await;
    assert_eq!(status, 200, "describe expected 200, got {status} with {body}");
    let url = body["DownloadUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("a finished job reports no DownloadUrl: {body}"))
        .to_string();
    let other_url = url.replace(job_id, "job-never-started");
    let (status, _media_type, _body) = fetch(&router, "GET", &other_url, None).await;
    assert_eq!(
        status, 404,
        "an address naming a job this store does not hold reaches no bundle"
    );
}
