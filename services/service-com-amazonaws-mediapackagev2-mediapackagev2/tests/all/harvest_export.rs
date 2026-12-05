// SPDX-License-Identifier: CC0-1.0

//! What a harvest job LEAVES BEHIND in its destination, and which terminal status that
//! decides.
//!
//! THE RULE UNDER TEST. A harvest job exports the manifests it names to the S3 destination
//! the submission carried: `CreateHarvestJob` "Creates a new harvest job to export content
//! from a MediaPackage v2 channel to an S3 bucket", `S3DestinationConfig$BucketName` is
//! "The name of an S3 bucket within which harvested content will be exported" and its
//! `DestinationPath` "The path within the specified S3 bucket where the harvested content
//! will be placed"
//! (`smithy_query(query="shape",shape="com.amazonaws.mediapackagev2#S3DestinationConfig",model_path="services/service-com-amazonaws-mediapackagev2-mediapackagev2/smithy-model/com-amazonaws-mediapackagev2-mediapackagev2.json")`).
//! So once the clock has made a job's harvest due, one manifest per harvested name IS an
//! object beneath that path of that bucket, and the job's terminal status is the OUTCOME of
//! that export: `COMPLETED` with no `ErrorMessage` where the object store took them, and
//! `FAILED` carrying the destination requirement where it could not.
//!
//! Every case drives real HTTP through the `MultiServiceRouter` over ONE engine carrying
//! this service's store and Amazon S3's — the way the assembled emulator runs them — so
//! each destination bucket is created with a real `CreateBucket` and each harvested manifest
//! is read back with a real `GetObject`.
//!
//! The rows differ along what the rule generalises over: the harvested FAMILY (HLS,
//! low-latency HLS, DASH, and several at once), how many names one family carries, the shape
//! of the destination path (nested, bare, trailing separator) and which bucket it is in. The
//! failure side varies how the destination stops being writable AFTER the submission was
//! accepted. A destination that could not be written to WHEN THE JOB WAS SUBMITTED is
//! refused outright rather than submitted — `tests/all/harvest_destination.rs` is the suite
//! for that pre-flight.
//!
//! The second half of the file is the OTHER half of that settlement: how many exports one
//! call carries out is bounded, and what a full budget may and may not defer. Its own
//! section comment states the rule.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_mediapackagev2_mediapackagev2::state;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, and the one its buckets are created in.
const REGION: &str = "us-west-2";

/// The channel group and channel every endpoint under test hangs off, matching the model's
/// `ResourceName` pattern `^[a-zA-Z0-9_-]+$`.
const GROUP: &str = "export-group";
/// See [`GROUP`].
const CHANNEL: &str = "export-channel";

/// `HarvestJobStatus` values this suite waits for, from the model's enum.
const QUEUED: &str = "QUEUED";
/// See [`QUEUED`].
const COMPLETED: &str = "COMPLETED";
/// See [`QUEUED`].
const FAILED: &str = "FAILED";

/// The media types a harvested manifest is stored under, as the service writes them.
const HLS_MEDIA_TYPE: &str = "application/vnd.apple.mpegurl";
/// See [`HLS_MEDIA_TYPE`].
const DASH_MEDIA_TYPE: &str = "application/dash+xml";

/// How often a row looks for the status the clock owes a job, and how long it keeps
/// looking.
///
/// The deadline is generous: it bounds a condition that has already been reached on an
/// idle machine in a few seconds, so a loaded or slower host only polls more times. What is
/// asserted is the CONDITION, never the elapsed time.
const POLL_INTERVAL: Duration = Duration::from_millis(25);
/// See [`POLL_INTERVAL`].
const POLL_DEADLINE: Duration = Duration::from_secs(120);

/// One emulator: this service and Amazon S3 on a single shared engine behind the production
/// router — what `core/router` assembles, narrowed to the two services the rule spans.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // This suite signs nothing: it exercises handler behaviour, not authentication.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_mediapackagev2_mediapackagev2::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router
}

/// What one request to a service's front door answered: the status, the `Content-Type` it
/// was served with, and the body bytes.
struct Answer {
    status: u16,
    media_type: String,
    body: Vec<u8>,
}

/// One request to the front door of `signing_name`, signed for [`REGION`].
async fn send(
    router: &MultiServiceRouter,
    method: &str,
    signing_name: &str,
    path: &str,
    body: &[u8],
) -> Answer {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", &host)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=0123456789abcdef"
            ),
        )
        .header("content-type", "application/json")
        .body(bytes::Bytes::copy_from_slice(body))
        .expect("a well-formed test request");
    let response = router.dispatch(request).await;
    Answer {
        status: response.status().as_u16(),
        media_type: response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string(),
        body: response.body().to_vec(),
    }
}

/// One MediaPackageV2 control-plane request, with the body parsed as JSON.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let answered = send(router, method, "mediapackagev2", path, payload.as_bytes()).await;
    let parsed = if answered.body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&answered.body).unwrap_or(Value::Null)
    };
    (answered.status, parsed)
}

/// `PUT /<bucket>` — `CreateBucket` through Amazon S3's own front door.
async fn create_bucket(router: &MultiServiceRouter, bucket: &str) {
    let body = format!(
        "<CreateBucketConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
         <LocationConstraint>{REGION}</LocationConstraint>\
         </CreateBucketConfiguration>"
    );
    let answered = send(router, "PUT", "s3", &format!("/{bucket}"), body.as_bytes()).await;
    assert_eq!(
        answered.status,
        200,
        "the destination bucket {bucket:?} must be created first, got {} {:?}",
        answered.status,
        String::from_utf8_lossy(&answered.body)
    );
}

/// `DELETE /<bucket>` — `DeleteBucket`, which a bucket holding no object accepts.
async fn delete_bucket(router: &MultiServiceRouter, bucket: &str) {
    let answered = send(router, "DELETE", "s3", &format!("/{bucket}"), &[]).await;
    assert_eq!(
        answered.status,
        204,
        "the destination bucket {bucket:?} must be removable, got {} {:?}",
        answered.status,
        String::from_utf8_lossy(&answered.body)
    );
}

/// `GET /<bucket>/<key>` — `GetObject` through Amazon S3's own front door.
async fn get_object(router: &MultiServiceRouter, bucket: &str, key: &str) -> Answer {
    send(router, "GET", "s3", &format!("/{bucket}/{key}"), &[]).await
}

/// Create the channel group and channel every endpoint under test hangs off.
async fn provision(router: &MultiServiceRouter) {
    let (status, body) = call(
        router,
        "POST",
        "/channelGroup",
        Some(json!({"ChannelGroupName": GROUP})),
    )
    .await;
    assert_eq!(status, 200, "setup: CreateChannelGroup got {status} {body}");
    let (status, body) = call(
        router,
        "POST",
        &format!("/channelGroup/{GROUP}/channel"),
        Some(json!({"ChannelName": CHANNEL})),
    )
    .await;
    assert_eq!(status, 200, "setup: CreateChannel got {status} {body}");
}

/// Epoch seconds, `offset` from now.
fn epoch_seconds_from_now(offset: f64) -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock after the epoch")
        .as_secs_f64()
        + offset
}

/// One harvest under test: the endpoint it exports from, what it harvests, where it writes,
/// and which objects that must leave in the destination.
struct Row {
    /// What a failing assertion calls this row.
    case: &'static str,
    endpoint: &'static str,
    job: &'static str,
    /// The container type the endpoint packages with, which decides the manifest families
    /// it may publish.
    container_type: &'static str,
    /// The manifest names the endpoint publishes, per family.
    hls: &'static [&'static str],
    low_latency_hls: &'static [&'static str],
    dash: &'static [&'static str],
    /// The names the job harvests, per family — a subset of what the endpoint publishes.
    harvested_hls: &'static [&'static str],
    harvested_low_latency_hls: &'static [&'static str],
    harvested_dash: &'static [&'static str],
    bucket: &'static str,
    path: &'static str,
    /// Every object the harvest must leave, as `(key, media type)`.
    expected: &'static [(&'static str, &'static str)],
}

/// The harvests this suite drives, one row per point of the class the rule generalises
/// over.
const ROWS: &[Row] = &[
    Row {
        case: "one HLS manifest, a nested path",
        endpoint: "export-hls",
        job: "export-hls-job",
        container_type: "TS",
        hls: &["index"],
        low_latency_hls: &[],
        dash: &[],
        harvested_hls: &["index"],
        harvested_low_latency_hls: &[],
        harvested_dash: &[],
        bucket: "export-harvests",
        path: "harvests/2026/01/01/",
        expected: &[("harvests/2026/01/01/index.m3u8", HLS_MEDIA_TYPE)],
    },
    Row {
        case: "two HLS manifests of one endpoint, a bare path",
        endpoint: "export_two_hls",
        job: "export-two-hls-job",
        container_type: "TS",
        hls: &["primary", "secondary"],
        low_latency_hls: &[],
        dash: &[],
        harvested_hls: &["primary", "secondary"],
        harvested_low_latency_hls: &[],
        harvested_dash: &[],
        bucket: "export-harvests",
        path: "out",
        expected: &[
            ("out/primary.m3u8", HLS_MEDIA_TYPE),
            ("out/secondary.m3u8", HLS_MEDIA_TYPE),
        ],
    },
    Row {
        case: "one DASH manifest, a dotted bucket",
        endpoint: "Export3Dash",
        job: "Export3DashJob",
        container_type: "CMAF",
        hls: &["unharvested"],
        low_latency_hls: &[],
        dash: &["presentation"],
        harvested_hls: &[],
        harvested_low_latency_hls: &[],
        harvested_dash: &["presentation"],
        bucket: "export.harvests.two",
        path: "replay/",
        expected: &[("replay/presentation.mpd", DASH_MEDIA_TYPE)],
    },
    Row {
        case: "every harvestable family at once",
        endpoint: "export-all-families",
        job: "export-all-families-job",
        container_type: "CMAF",
        hls: &["hls-one"],
        low_latency_hls: &["ll-one"],
        dash: &["dash-one"],
        harvested_hls: &["hls-one"],
        harvested_low_latency_hls: &["ll-one"],
        harvested_dash: &["dash-one"],
        bucket: "export-harvests-third",
        path: "all/families/",
        expected: &[
            ("all/families/hls-one.m3u8", HLS_MEDIA_TYPE),
            ("all/families/ll-one.m3u8", HLS_MEDIA_TYPE),
            ("all/families/dash-one.mpd", DASH_MEDIA_TYPE),
        ],
    },
];

/// The manifest list a create or a harvest body carries for one family.
fn manifest_list(names: &[&str]) -> Value {
    Value::Array(
        names
            .iter()
            .map(|name| json!({"ManifestName": name}))
            .collect(),
    )
}

/// Create the origin endpoint `row` harvests, publishing the manifests it names.
async fn create_endpoint(router: &MultiServiceRouter, row: &Row) {
    let mut body = json!({
        "OriginEndpointName": row.endpoint,
        "ContainerType": row.container_type,
    });
    for (member, names) in [
        ("HlsManifests", row.hls),
        ("LowLatencyHlsManifests", row.low_latency_hls),
        ("DashManifests", row.dash),
    ] {
        if !names.is_empty() {
            body[member] = manifest_list(names);
        }
    }
    let (status, answered) = call(
        router,
        "POST",
        &format!("/channelGroup/{GROUP}/channel/{CHANNEL}/originEndpoint"),
        Some(body),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?}: CreateOriginEndpoint expected 200, got {status} {answered}",
        row.case
    );
}

/// The job collection of `row`'s endpoint.
fn jobs_path(endpoint: &str) -> String {
    format!("/channelGroup/{GROUP}/channel/{CHANNEL}/originEndpoint/{endpoint}/harvestJob")
}

/// Submit `row`'s harvest job to `bucket`, over a window that has opened and closes almost
/// at once, so the export the clock owes falls due while the row runs.
async fn submit(router: &MultiServiceRouter, row: &Row, bucket: &str) {
    let now = epoch_seconds_from_now(0.0);
    let mut harvested = json!({});
    for (member, names) in [
        ("HlsManifests", row.harvested_hls),
        ("LowLatencyHlsManifests", row.harvested_low_latency_hls),
        ("DashManifests", row.harvested_dash),
    ] {
        if !names.is_empty() {
            harvested[member] = manifest_list(names);
        }
    }
    let (status, created) = call(
        router,
        "POST",
        &jobs_path(row.endpoint),
        Some(json!({
            "HarvestJobName": row.job,
            "HarvestedManifests": harvested,
            "ScheduleConfiguration": {"StartTime": now - 5.0, "EndTime": now + 1.0},
            "Destination": {"S3Destination": {
                "BucketName": bucket,
                "DestinationPath": row.path,
            }},
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?}: CreateHarvestJob expected 200, got {status} {created}",
        row.case
    );
    assert_eq!(
        created["Status"].as_str().unwrap_or_default(),
        QUEUED,
        "case {:?}: a submitted job is accepted QUEUED, got {created}",
        row.case
    );
}

/// `GetHarvestJob` on `row`'s job.
async fn read_job(router: &MultiServiceRouter, row: &Row) -> Value {
    let (status, body) = call(
        router,
        "GET",
        &format!("{}/{}", jobs_path(row.endpoint), row.job),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?}: GetHarvestJob expected 200, got {status} {body}",
        row.case
    );
    body
}

/// Read `row`'s job until the clock has taken it to a status it cannot leave, and answer
/// that reading.
///
/// Waits for the CONDITION rather than for a time: a job that has not reached one yet is
/// looked at again, until [`POLL_DEADLINE`] passes.
async fn await_terminal(router: &MultiServiceRouter, row: &Row) -> Value {
    let deadline = std::time::Instant::now() + POLL_DEADLINE;
    let mut last = Value::Null;
    while std::time::Instant::now() < deadline {
        last = read_job(router, row).await;
        let status = last["Status"].as_str().unwrap_or_default();
        if status == COMPLETED || status == FAILED || status == "CANCELLED" {
            return last;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!(
        "case {:?}: the job never reached a terminal status, last read {last}",
        row.case
    )
}

/// The status `ListHarvestJobs` reports for `row`'s job — the OTHER reporting path through
/// the same settlement.
async fn listed_status(router: &MultiServiceRouter, row: &Row) -> String {
    let (status, body) = call(
        router,
        "GET",
        &format!("/channelGroup/{GROUP}/harvestJob?maxResults=100"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?}: ListHarvestJobs expected 200, got {status} {body}",
        row.case
    );
    let items = body["Items"].as_array().cloned().unwrap_or_default();
    let item = items
        .iter()
        .find(|item| item["HarvestJobName"] == json!(row.job))
        .unwrap_or_else(|| panic!("case {:?}: the list must report the job: {body}", row.case));
    item["Status"].as_str().unwrap_or_default().to_string()
}

#[tokio::test]
async fn a_due_harvest_writes_its_manifests_and_then_reports_completed() {
    let router = emulator();
    provision(&router).await;
    for bucket in [
        "export-harvests",
        "export.harvests.two",
        "export-harvests-third",
    ] {
        create_bucket(&router, bucket).await;
    }

    // Every job is submitted first, so the clock runs each row's window down at once.
    for row in ROWS {
        create_endpoint(&router, row).await;
        submit(&router, row, row.bucket).await;
        // Before the clock has made the harvest due the destination holds nothing: the
        // export is work the clock owes, not something the submit did.
        for (key, _) in row.expected {
            let answered = get_object(&router, row.bucket, key).await;
            assert_eq!(
                answered.status, 404,
                "case {:?}: {key} must not be in the destination while the job is still \
                 {QUEUED}, got {}",
                row.case, answered.status
            );
        }
    }

    for row in ROWS {
        let case = row.case;
        let settled = await_terminal(&router, row).await;
        assert_eq!(
            settled["Status"].as_str().unwrap_or_default(),
            COMPLETED,
            "case {case:?}: a harvest whose manifests the destination took must report \
             {COMPLETED}, got {settled}"
        );
        assert_eq!(
            settled["ErrorMessage"], Value::Null,
            "case {case:?}: a job that met no issue reports no error message, got {settled}"
        );
        assert_eq!(
            listed_status(&router, row).await,
            COMPLETED,
            "case {case:?}: ListHarvestJobs must agree with GetHarvestJob about the status"
        );

        // The objects are in the destination, readable through Amazon S3's own front door,
        // each under the media type its family's manifest is served as.
        for (key, media_type) in row.expected {
            let answered = get_object(&router, row.bucket, key).await;
            let document = String::from_utf8_lossy(&answered.body).to_string();
            assert_eq!(
                answered.status, 200,
                "case {case:?}: the harvested manifest must be readable at {}/{key}, got {} \
                 {document:?}",
                row.bucket, answered.status
            );
            assert_eq!(
                answered.media_type, *media_type,
                "case {case:?}: expected {key} served as {media_type:?}, got {:?}",
                answered.media_type
            );
            // The document is the top-level manifest of its family: a closed playlist for
            // the HLS families, a static presentation for DASH.
            let marker = if *media_type == DASH_MEDIA_TYPE {
                "mediaPresentationDuration"
            } else {
                "#EXTM3U"
            };
            assert!(
                document.contains(marker),
                "case {case:?}: {key} must carry {marker:?}, got {document:?}"
            );
        }

        // And it stays there: a terminal job owes nothing further, so a later read neither
        // moves the status nor rotates the version of the job.
        let again = read_job(&router, row).await;
        for member in ["Status", "ETag", "ModifiedAt", "ErrorMessage"] {
            assert_eq!(
                again[member], settled[member],
                "case {case:?}: reading again must not move {member}, got {} where {} was \
                 reported",
                again[member], settled[member]
            );
        }
    }
}

#[tokio::test]
async fn a_harvest_whose_manifests_cannot_be_placed_reports_failed() {
    let router = emulator();
    provision(&router).await;
    // Each row's destination IS created — a submission naming a bucket the object store does
    // not hold is refused outright — and then DELETED while the job is still harvesting, so
    // by the time the clock makes the export due the manifests have nowhere to go. The
    // buckets differ in the form of their names, so the outcome is not a property of one
    // spelling.
    let doomed = ["export-doomed", "export.doomed.two", "doomed3", "dmd"];

    for (row, bucket) in ROWS.iter().zip(doomed) {
        create_endpoint(&router, row).await;
        create_bucket(&router, bucket).await;
        submit(&router, row, bucket).await;
        delete_bucket(&router, bucket).await;
    }

    for (row, bucket) in ROWS.iter().zip(doomed) {
        let case = row.case;
        let settled = await_terminal(&router, row).await;
        assert_eq!(
            settled["Status"].as_str().unwrap_or_default(),
            FAILED,
            "case {case:?}: a harvest whose manifests the destination {bucket:?} could not \
             take must report {FAILED}, got {settled}"
        );
        assert_eq!(
            settled["ErrorMessage"].as_str().unwrap_or_default(),
            state::harvest_destination::writable_destination_requirement(),
            "case {case:?}: a failed harvest reports the destination requirement it did not \
             meet, got {settled}"
        );
        for (key, _) in row.expected {
            let answered = get_object(&router, bucket, key).await;
            assert_ne!(
                answered.status, 200,
                "case {case:?}: a failed harvest must have left nothing at {bucket}/{key}"
            );
        }
    }
}

// ---------------------------------------------------------------------------------------
// What a reader reports for the jobs a call reaches AFTER its export budget is full.
//
// THE RULE. The status a reporting operation reports for a harvest job is decided by the
// window the caller scheduled, and never by how much OTHER work the call answering it
// happens to carry out: every job the call addressed gets the status change the clock
// already owed it, however many jobs of that scope owe an export. What one call bounds is
// only how many of those EXPORTS it carries out
// (`state::harvest_export::MAX_HARVESTS_PER_CALL`); a job whose export is deferred keeps
// the status the clock has given it until a later call carries that export out.
//
// So the two readers answer alike — `ListHarvestJobs` reports the status `GetHarvestJob`
// reports for the same job — and the list's `Status` filter is applied to the statuses the
// jobs HAVE: a job the clock has taken out of QUEUED is never returned by a QUEUED filter
// nor withheld from an IN_PROGRESS one.
//
// The rows differ along what the rule generalises over: HOW MANY jobs of the group owe an
// export when the one call arrives — none, one short of the per-call export bound, exactly
// it, one past it, several past it — and which `Status` filter that call carries.
//
// No row waits for a time. A row's subject group is left untouched between its creates and
// the ONE call being judged, because a reporting call settles the whole group and a second
// one would carry the deferred exports out and take the pressure off the bound; the clock
// is watched through a PROBE job in ANOTHER channel group instead, which settling the
// subject group never reaches.
// ---------------------------------------------------------------------------------------

/// The remaining status of `HarvestJobStatus` this file names (see [`QUEUED`]).
const IN_PROGRESS: &str = "IN_PROGRESS";

/// The bound on how many exports ONE call carries out — the only thing a full export budget
/// may defer.
const EXPORT_BUDGET: usize = state::harvest_export::MAX_HARVESTS_PER_CALL;

/// The origin endpoint every job of a row hangs off, the manifest each one harvests, and the
/// bucket they all export to. All match the model's `ResourceName` pattern
/// `^[a-zA-Z0-9_-]+$`.
const BUDGET_ENDPOINT: &str = "budget-endpoint";
/// See [`BUDGET_ENDPOINT`].
const BUDGET_MANIFEST: &str = "index";
/// See [`BUDGET_ENDPOINT`].
const BUDGET_BUCKET: &str = "budget-harvests";

/// The job whose status every row judges. It sorts AFTER every export-due job of its
/// endpoint, so the walk reaches it only once the call has collected every export it is
/// going to collect.
const LATE_JOB: &str = "zzz-late";

/// The job of the OTHER channel group each row watches the clock through.
const PROBE_JOB: &str = "probe";

/// How far ahead [`LATE_JOB`]'s window opens: late enough that the job is accepted QUEUED
/// and the clock owes it IN_PROGRESS only after the creates are done, and soon enough that
/// the transition is already owed by the time the probe job below has ended.
const LATE_WINDOW_OPENS_IN: f64 = 4.0;

/// How long [`LATE_JOB`]'s window stays open: long enough that no row ever makes its export
/// due, so the only thing the clock owes it is the status change under test.
const LATE_WINDOW_LENGTH: f64 = 3_600.0;

/// One row: how many jobs of the subject group owe an export when the judged call arrives,
/// and the `Status` filter that call carries.
#[derive(Debug, Clone, Copy)]
struct BudgetRow {
    label: &'static str,
    /// Jobs whose scheduled window has closed, each owing its export.
    due_exports: usize,
    /// `ListHarvestJobsRequest$Status`, or `None` for an unfiltered page.
    filter: Option<&'static str>,
}

/// The name of the `index`th export-due job. Every one of them sorts before [`LATE_JOB`].
fn due_job_name(index: usize) -> String {
    format!("due-{index:03}")
}

/// The job collection of one group's endpoint.
fn budget_jobs_path(group: &str) -> String {
    format!("/channelGroup/{group}/channel/{CHANNEL}/originEndpoint/{BUDGET_ENDPOINT}/harvestJob")
}

/// The key one job's harvested manifest is written at: its own destination path, so no two
/// jobs of a row write the same object.
fn budget_object_key(job: &str) -> String {
    format!("{job}/{BUDGET_MANIFEST}.m3u8")
}

/// A member of a job projection, as a string (`""` when absent).
fn status_of(job: &Value) -> String {
    job["Status"].as_str().unwrap_or_default().to_string()
}

/// Create `group` with the channel and origin endpoint a harvest job needs.
async fn budget_hierarchy(router: &MultiServiceRouter, case: &str, group: &str) {
    let (status, body) = call(
        router,
        "POST",
        "/channelGroup",
        Some(json!({"ChannelGroupName": group})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateChannelGroup expected 200, got {status} {body}"
    );
    let (status, body) = call(
        router,
        "POST",
        &format!("/channelGroup/{group}/channel"),
        Some(json!({"ChannelName": CHANNEL})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateChannel expected 200, got {status} {body}"
    );
    let (status, body) = call(
        router,
        "POST",
        &format!("/channelGroup/{group}/channel/{CHANNEL}/originEndpoint"),
        Some(json!({
            "OriginEndpointName": BUDGET_ENDPOINT,
            "ContainerType": "TS",
            "HlsManifests": manifest_list(&[BUDGET_MANIFEST]),
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateOriginEndpoint expected 200, got {status} {body}"
    );
}

/// Submit one harvest job named `name` for the window `[start, end)` (epoch seconds), to its
/// own path of the shared destination bucket.
async fn budget_create_job(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    name: &str,
    start: f64,
    end: f64,
) {
    let (status, created) = call(
        router,
        "POST",
        &budget_jobs_path(group),
        Some(json!({
            "HarvestJobName": name,
            "HarvestedManifests": {"HlsManifests": manifest_list(&[BUDGET_MANIFEST])},
            "ScheduleConfiguration": {"StartTime": start, "EndTime": end},
            "Destination": {"S3Destination": {
                "BucketName": BUDGET_BUCKET,
                "DestinationPath": format!("{name}/"),
            }},
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateHarvestJob for {name:?} expected 200, got {status} {created}"
    );
    assert_eq!(
        status_of(&created),
        QUEUED,
        "case {case:?}: {name:?} must be accepted {QUEUED}, got {created}"
    );
}

/// `GetHarvestJob` on one job of `group`.
async fn budget_read_job(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    name: &str,
) -> Value {
    let (status, body) = call(
        router,
        "GET",
        &format!("{}/{name}", budget_jobs_path(group)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetHarvestJob for {name:?} expected 200, got {status} {body}"
    );
    body
}

/// One `ListHarvestJobs` page over `group`, optionally narrowed by a `Status` filter.
async fn budget_list_jobs(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    filter: Option<&str>,
) -> Vec<Value> {
    let narrowing = filter
        .map(|wanted| format!("&includeStatus={wanted}"))
        .unwrap_or_default();
    let (status, body) = call(
        router,
        "GET",
        &format!("/channelGroup/{group}/harvestJob?maxResults=100{narrowing}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListHarvestJobs expected 200, got {status} {body}"
    );
    assert_eq!(
        body["NextToken"],
        Value::Null,
        "case {case:?}: every job of the row fits one page, got {body}"
    );
    body["Items"].as_array().cloned().unwrap_or_default()
}

/// The item of a page naming one job, if the page carries it.
fn listed<'a>(page: &'a [Value], name: &str) -> Option<&'a Value> {
    page.iter().find(|item| item["HarvestJobName"] == json!(name))
}

/// How many jobs of a page report `status`.
fn count_with_status(page: &[Value], status: &str) -> usize {
    page.iter().filter(|item| status_of(item) == status).count()
}

/// Wait until the clock has taken the probe job of `group` to a status it cannot leave,
/// which is what says every instant the subject group's jobs were owed something at has
/// passed.
///
/// Waits for the CONDITION rather than for a time, and looks only at a group that settling
/// the subject group never reaches.
async fn await_probe_end(router: &MultiServiceRouter, case: &str, group: &str) {
    let deadline = std::time::Instant::now() + POLL_DEADLINE;
    let mut last = Value::Null;
    while std::time::Instant::now() < deadline {
        last = budget_read_job(router, case, group, PROBE_JOB).await;
        let status = status_of(&last);
        if status == COMPLETED || status == FAILED {
            return;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: the probe job never ended, last read {last}");
}

/// Set a row up and answer the ONE `ListHarvestJobs` page that judges it: `due_exports` jobs
/// whose window has closed, plus [`LATE_JOB`] whose window opens while the creates run, read
/// once the clock owes every one of them something.
async fn judged_page(row: &BudgetRow, group: &str) -> (MultiServiceRouter, Vec<Value>) {
    let case = row.label;
    let router = emulator();
    create_bucket(&router, BUDGET_BUCKET).await;
    budget_hierarchy(&router, case, group).await;

    // Jobs whose scheduled window closed long ago: each is owed IN_PROGRESS and then the
    // export its destination is waiting for.
    let now = epoch_seconds_from_now(0.0).floor();
    for index in 0..row.due_exports {
        let name = due_job_name(index);
        budget_create_job(&router, case, group, &name, now - 7_200.0, now - 3_600.0).await;
    }
    // The job under test, which sorts after every one of them. Its window opens later and
    // stays open, so the only thing the clock owes it is the status change.
    budget_create_job(
        &router,
        case,
        group,
        LATE_JOB,
        now + LATE_WINDOW_OPENS_IN,
        now + LATE_WINDOW_OPENS_IN + LATE_WINDOW_LENGTH,
    )
    .await;
    let accepted = budget_read_job(&router, case, group, LATE_JOB).await;
    assert_eq!(
        status_of(&accepted),
        QUEUED,
        "case {case:?}: a read before the window opens must still report {QUEUED}, got \
         {accepted}"
    );

    // The probe: a job of ANOTHER channel group, created last and scheduled like the
    // export-due ones, so the instant it ends is at or after every instant a job of the
    // subject group was owed something at. Reading it settles its own group only.
    let probe_group = format!("{group}-probe");
    budget_hierarchy(&router, case, &probe_group).await;
    let probe_now = epoch_seconds_from_now(0.0).floor();
    budget_create_job(
        &router,
        case,
        &probe_group,
        PROBE_JOB,
        probe_now - 7_200.0,
        probe_now - 3_600.0,
    )
    .await;
    await_probe_end(&router, case, &probe_group).await;

    let page = budget_list_jobs(&router, case, group, row.filter).await;
    (router, page)
}

/// The unfiltered table: how many exports the one call owes, from none through the per-call
/// export bound to several past it.
const UNFILTERED_ROWS: &[BudgetRow] = &[
    BudgetRow {
        label: "no export is due at all",
        due_exports: 0,
        filter: None,
    },
    BudgetRow {
        label: "one export short of the per-call bound",
        due_exports: EXPORT_BUDGET - 1,
        filter: None,
    },
    BudgetRow {
        label: "exactly the per-call bound of exports",
        due_exports: EXPORT_BUDGET,
        filter: None,
    },
    BudgetRow {
        label: "one export past the per-call bound",
        due_exports: EXPORT_BUDGET + 1,
        filter: None,
    },
    BudgetRow {
        label: "several exports past the per-call bound",
        due_exports: EXPORT_BUDGET + 3,
        filter: None,
    },
];

/// THE RULE — a full export budget defers exports, never the status change the clock owes a
/// job: the job the walk reaches last reports the status it HAS, and both readers report it.
#[tokio::test]
async fn a_full_export_budget_defers_no_status_the_clock_already_owed() {
    for (index, row) in UNFILTERED_ROWS.iter().enumerate() {
        let case = row.label;
        let group = format!("budget-group-{index}");
        let (router, page) = judged_page(row, &group).await;

        assert_eq!(
            page.len(),
            row.due_exports + 1,
            "case {case:?}: the page must carry every job of the group, got {page:?}"
        );
        let late = listed(&page, LATE_JOB)
            .unwrap_or_else(|| panic!("case {case:?}: the page must carry {LATE_JOB:?}: {page:?}"));
        assert_eq!(
            status_of(late),
            IN_PROGRESS,
            "case {case:?}: the clock opened this job's window, so the list must report \
             {IN_PROGRESS}, got {late}"
        );

        // Every job of the group was owed its exit from QUEUED by the instant the page was
        // read, whichever of them the call had budget to export.
        assert_eq!(
            count_with_status(&page, QUEUED),
            0,
            "case {case:?}: no job the clock has taken out of {QUEUED} may be reported \
             {QUEUED}, got {page:?}"
        );

        // The bound still bounds what it is for: ONE call carries out at most that many
        // exports, so the jobs past it are still harvesting rather than ended.
        assert_eq!(
            count_with_status(&page, COMPLETED),
            row.due_exports.min(EXPORT_BUDGET),
            "case {case:?}: one call carries out at most {EXPORT_BUDGET} exports, got {page:?}"
        );

        // The other reader agrees about the job the walk reached last: two reads of one
        // unchanged job report one status, one entity tag and one modification instant.
        let read = budget_read_job(&router, case, &group, LATE_JOB).await;
        for member in ["Status", "ETag", "ModifiedAt", "ErrorMessage"] {
            assert_eq!(
                read[member], late[member],
                "case {case:?}: GetHarvestJob must report the {member} the list reported, got \
                 {} where {} was listed",
                read[member], late[member]
            );
        }

        if row.due_exports > EXPORT_BUDGET {
            // What the budget DID defer is the export, and only until the next call: the
            // first job of the walk has its manifest in the destination already, the last
            // one has it after one more call, and its status follows that export.
            let first = due_job_name(0);
            let answered = get_object(&router, BUDGET_BUCKET, &budget_object_key(&first)).await;
            assert_eq!(
                answered.status, 200,
                "case {case:?}: the export the call had budget for must be in the \
                 destination, got {}",
                answered.status
            );
            let last = due_job_name(row.due_exports - 1);
            let key = budget_object_key(&last);
            let answered = get_object(&router, BUDGET_BUCKET, &key).await;
            assert_eq!(
                answered.status, 404,
                "case {case:?}: the deferred export must not be in the destination yet, got {}",
                answered.status
            );
            let next = budget_list_jobs(&router, case, &group, None).await;
            let deferred = listed(&next, &last).unwrap_or_else(|| {
                panic!("case {case:?}: the next page must carry {last:?}: {next:?}")
            });
            assert_eq!(
                status_of(deferred),
                COMPLETED,
                "case {case:?}: the next call carries the deferred export out, got {deferred}"
            );
            let answered = get_object(&router, BUDGET_BUCKET, &key).await;
            assert_eq!(
                answered.status, 200,
                "case {case:?}: the deferred export must be in the destination after the \
                 next call, got {}",
                answered.status
            );
        }
    }
}

/// The filtered table: the same group, read once through each `Status` filter whose answer
/// the status of the job under test decides.
const FILTERED_ROWS: &[BudgetRow] = &[
    BudgetRow {
        label: "an IN_PROGRESS filter past the per-call export bound",
        due_exports: EXPORT_BUDGET + 1,
        filter: Some(IN_PROGRESS),
    },
    BudgetRow {
        label: "a QUEUED filter past the per-call export bound",
        due_exports: EXPORT_BUDGET + 1,
        filter: Some(QUEUED),
    },
];

/// THE RULE, applied by the filter — a `Status` filter is applied to the statuses the jobs
/// HAVE, the jobs the walk reaches after the call's export budget is full included.
#[tokio::test]
async fn the_status_filter_is_applied_to_the_status_the_clock_has_given_each_job() {
    for (index, row) in FILTERED_ROWS.iter().enumerate() {
        let case = row.label;
        let wanted = row.filter.unwrap_or_default();
        let group = format!("budget-filter-group-{index}");
        let (router, page) = judged_page(row, &group).await;

        for item in &page {
            assert_eq!(
                status_of(item),
                wanted,
                "case {case:?}: a filtered page carries only {wanted} jobs, got {item}"
            );
        }
        assert_eq!(
            listed(&page, LATE_JOB).is_some(),
            wanted == IN_PROGRESS,
            "case {case:?}: the job the clock has taken into its window is reported by an \
             {IN_PROGRESS} filter and by no other, got a page of {} job(s): {page:?}",
            page.len()
        );
        if wanted == IN_PROGRESS {
            // The job whose export the budget deferred is IN_PROGRESS as well, so the
            // filter carries it too: what was deferred is the export, not the status.
            assert_eq!(
                page.len(),
                row.due_exports - EXPORT_BUDGET + 1,
                "case {case:?}: the jobs with no export budget left are {IN_PROGRESS} too, \
                 got {page:?}"
            );
        }

        // Whatever the filter did, the job itself is at the status the clock gave it.
        let read = budget_read_job(&router, case, &group, LATE_JOB).await;
        assert_eq!(
            status_of(&read),
            IN_PROGRESS,
            "case {case:?}: GetHarvestJob must report {IN_PROGRESS}, got {read}"
        );
    }
}
