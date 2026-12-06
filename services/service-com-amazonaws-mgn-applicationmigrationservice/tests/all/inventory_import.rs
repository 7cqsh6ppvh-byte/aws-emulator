// SPDX-License-Identifier: CC0-1.0

//! The mgn inventory IMPORT flow, end to end over HTTP: `StartImport`, `ListImports` and
//! `ListImportErrors`, over an inventory sheet staged in the emulator's own Amazon S3.
//!
//! RULE under test. An import is a bulk WRITE of the migration plan read out of one Amazon
//! S3 object: each row of the sheet names the wave, the application and the source server it
//! places, each heading names the entity and the property it carries
//! (`mgn:wave:name`, `mgn:app:description` — the import template's own column names, behind
//! an optional namespace label), and a row's records are placed BY NAME — a name the account
//! does not hold mints the record and counts as created, a name it holds is changed in place
//! and counts as modified. The task the call answers (HTTP 202) echoes the object it was
//! pointed at, reports those per-entity counts, settles from `STARTED` to `SUCCEEDED` (or to
//! `FAILED`, when its sheet could not be read at all), and `ListImportErrors` reports every
//! row the import could not place and nothing else. `clientToken` is modelled
//! `@idempotencyToken`, so a repeat carrying the same arguments answers the FIRST import and
//! starts nothing, while a repeat carrying different arguments is refused
//! `ConflictException`.
//!
//! Every assertion goes through the router's `dispatch`, so it exercises the same restJson1
//! deserialize → handle → serialize path a client drives, and the object store is MOUNTED
//! beside this service on one engine — what the assembled emulator does — so what an import
//! places is grounded in what Amazon S3 served rather than in anything this suite seeded.
//!
//! The `Imports` harness this suite defines is the ONE harness of this target that mounts the
//! object store beside this service; `import_runs_without_onboarding.rs` drives the same flow
//! through it on a store nothing has onboarded.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_mgn_applicationmigrationservice::state::{service_state, SourceServer};
use service_com_amazonaws_mgn_applicationmigrationservice::{
    ComAmazonawsMgnApplicationmigrationserviceState as MgnState, EmulatedService,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::application_lifecycle::{error_code, withdraw_initialization, EMULATOR_ACCOUNT, OTHER_ACCOUNT};

/// The region every request signs for; it is the region every ARN must carry.
const REGION: &str = "us-west-2";

/// The bucket the inventory sheets are staged in.
pub(crate) const BUCKET: &str = "migration-inventory";

/// The key the one-sheet cases stage their sheet under. `.csv`, as the modelled `S3Key`
/// pattern (`^[^\x00]{1,1020}\.csv$`) requires of an import source.
const SHEET_KEY: &str = "inventory/servers.csv";

/// How long a settlement may take before these cases give up: generously more than the
/// span the emulator settles an import after, so a loaded host still passes.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long to wait between two looks at an import's status.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// The `ImportStatus` values of an import that has not settled yet, from the model's
/// `ImportStatus` (`PENDING`, `STARTED`, `FAILED`, `SUCCEEDED`).
pub(crate) const RUNNING_STATUSES: &[&str] = &["PENDING", "STARTED"];

/// One emulator with this service AND the object store mounted on one engine.
pub(crate) struct Imports {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Imports {
    /// An emulator whose account is initialized and whose object store holds [`BUCKET`].
    async fn new() -> Self {
        let emulator = Self::fresh().await;
        let (status, body) = emulator.call("InitializeService", &json!({})).await;
        assert_eq!(
            status, 204,
            "InitializeService: expected 204, got {status} with {body:?}"
        );
        emulator
    }

    /// A FRESHLY started emulator whose object store holds [`BUCKET`] and on which nothing
    /// has been called: no `InitializeService`, so what it answers is what a client's first
    /// call to it is answered with.
    pub(crate) async fn fresh() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        let emulator = Self { router, engine };
        let configuration = format!(
            "<CreateBucketConfiguration><LocationConstraint>{REGION}</LocationConstraint>\
             </CreateBucketConfiguration>"
        );
        let status = emulator
            .s3("PUT", &format!("/{BUCKET}"), configuration.as_bytes())
            .await;
        assert_eq!(status, 200, "CreateBucket: expected 200, got {status}");
        emulator
    }

    /// `POST /<operation>` against this service, answering the status and parsed body.
    pub(crate) async fn call(&self, operation: &str, body: &Value) -> (u16, Value) {
        let host = format!("mgn.{REGION}.amazonaws.com");
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{host}/{operation}"))
            .header("host", host)
            .header("content-type", "application/json")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIAEXAMPLEEXAMPLE/20260101/{REGION}/mgn/\
                     aws4_request, SignedHeaders=host, Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let raw = response.into_body();
        let parsed = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw)
                .unwrap_or_else(|error| panic!("{operation} answered a body that is not JSON: {error}"))
        };
        (status, parsed)
    }

    /// One request to the object store's own front door, path-style.
    async fn s3(&self, method: &str, path: &str, body: &[u8]) -> u16 {
        let host = format!("s3.{REGION}.amazonaws.com");
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{path}"))
            .header("host", host)
            .header("content-type", "text/csv")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIAEXAMPLEEXAMPLE/20260101/{REGION}/s3/\
                     aws4_request, SignedHeaders=host, Signature=0000"
                ),
            )
            .body(bytes::Bytes::copy_from_slice(body))
            .expect("a well-formed S3 request");
        self.router.dispatch(request).await.status().as_u16()
    }

    /// `GetObject` through the object store's own front door: the status the store answered
    /// and the bytes it served, as text.
    pub(crate) async fn object(&self, key: &str) -> (u16, String) {
        let host = format!("s3.{REGION}.amazonaws.com");
        let request = http::Request::builder()
            .method("GET")
            .uri(format!("https://{host}/{BUCKET}/{key}"))
            .header("host", host)
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIAEXAMPLEEXAMPLE/20260101/{REGION}/s3/\
                     aws4_request, SignedHeaders=host, Signature=0000"
                ),
            )
            .body(bytes::Bytes::new())
            .expect("a well-formed S3 request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let served = response.into_body();
        (status, String::from_utf8_lossy(&served).to_string())
    }

    /// `PutObject` of an inventory sheet, through the object store's own front door.
    pub(crate) async fn stage(&self, key: &str, sheet: &str) {
        let status = self
            .s3("PUT", &format!("/{BUCKET}/{key}"), sheet.as_bytes())
            .await;
        assert_eq!(
            status, 200,
            "staging s3://{BUCKET}/{key}: expected PutObject 200, got {status}"
        );
    }

    /// `StartImport` of the object at `key`, with `extra` merged into the request.
    pub(crate) async fn start(&self, key: &str, extra: Value) -> (u16, Value) {
        let mut body = json!({"s3BucketSource": {"s3Bucket": BUCKET, "s3Key": key}});
        if let Some(members) = extra.as_object() {
            for (name, value) in members {
                body[name] = value.clone();
            }
        }
        self.call("StartImport", &body).await
    }

    /// `StartImport`, asserting the modelled success status and answering the task.
    pub(crate) async fn started(&self, case: &str, key: &str, extra: Value) -> Value {
        let (status, body) = self.start(key, extra).await;
        assert_eq!(
            status, 202,
            "case {case:?}: StartImport expected 202, got {status} with {body:?}"
        );
        body["importTask"].clone()
    }

    /// `ListImports` with `request`, asserting 200.
    pub(crate) async fn list_imports(&self, request: &Value) -> Value {
        let (status, body) = self.call("ListImports", request).await;
        assert_eq!(
            status, 200,
            "ListImports expected 200, got {status} with {body:?}"
        );
        body
    }

    /// `ListImportErrors` for `import_id`, asserting 200.
    pub(crate) async fn list_import_errors(&self, import_id: &str) -> Value {
        let (status, body) = self
            .call("ListImportErrors", &json!({"importID": import_id}))
            .await;
        assert_eq!(
            status, 200,
            "ListImportErrors expected 200, got {status} with {body:?}"
        );
        body
    }

    /// The import `import_id` names, as `ListImports` reports it right now.
    async fn import(&self, import_id: &str) -> Value {
        let listed = self
            .list_imports(&json!({"filters": {"importIDs": [import_id]}}))
            .await;
        let items = listed["items"]
            .as_array()
            .unwrap_or_else(|| panic!("ListImports answered no items array: {listed:?}"));
        assert_eq!(
            items.len(),
            1,
            "ListImports filtered to {import_id} must report exactly that import, got {items:?}"
        );
        items[0].clone()
    }

    /// The import `import_id` names once it has SETTLED: looked at again until its status is
    /// no longer a running one, or a generous deadline passes.
    pub(crate) async fn settled(&self, case: &str, import_id: &str) -> Value {
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let task = self.import(import_id).await;
            let status = task["status"].as_str().unwrap_or_default().to_string();
            if !RUNNING_STATUSES.contains(&status.as_str()) {
                return task;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the import never settled, last seen {task:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Every wave of the account, as `ListWaves` reports them.
    pub(crate) async fn waves(&self) -> Vec<Value> {
        let (status, body) = self.call("ListWaves", &json!({})).await;
        assert_eq!(
            status, 200,
            "ListWaves expected 200, got {status} with {body:?}"
        );
        body["items"].as_array().cloned().unwrap_or_default()
    }

    /// Every application of the account, as `ListApplications` reports them.
    pub(crate) async fn applications(&self) -> Vec<Value> {
        let (status, body) = self.call("ListApplications", &json!({})).await;
        assert_eq!(
            status, 200,
            "ListApplications expected 200, got {status} with {body:?}"
        );
        body["items"].as_array().cloned().unwrap_or_default()
    }

    /// This service's store in the engine the emulator is assembled on, for the records a
    /// client has no implemented reader for yet.
    pub(crate) fn store(&self) -> engine::ServiceState<MgnState> {
        service_state(&*self.engine).expect("this service has a store in this engine")
    }

    /// Register a source server in the account, as an agent installation would: an import
    /// maps source servers to applications but never registers one.
    pub(crate) fn register_source_server(&self, source_server_id: &str) {
        let store: engine::ServiceState<MgnState> =
            service_state(&*self.engine).expect("this service has a store in this engine");
        let stored = store.lock().insert_source_server(SourceServer {
            source_server_id: source_server_id.to_string(),
            arn: format!("arn:aws:mgn:{REGION}:000000000000:source-server/{source_server_id}"),
            account_id: "000000000000".to_string(),
            ..SourceServer::default()
        });
        assert!(
            stored,
            "registering {source_server_id:?} must store it (the store bound was not reached)"
        );
    }

    /// Take the account this emulator serves out of the accounts this service is initialized
    /// for, so the account gate refuses it — through the ONE seam every suite of this target
    /// withdraws an initialization with.
    pub(crate) fn withdraw_initialization(&self) {
        let store: engine::ServiceState<MgnState> =
            service_state(&*self.engine).expect("this service has a store in this engine");
        withdraw_initialization(&store);
    }
}

/// The `createdCount`/`modifiedCount` pair one part of a task's summary reports.
pub(crate) fn counts(summary: &Value, part: &str) -> (i64, i64) {
    let part = &summary[part];
    (
        part["createdCount"].as_i64().unwrap_or(-1),
        part["modifiedCount"].as_i64().unwrap_or(-1),
    )
}

/// The wave of `waves` whose name is `name`, or `None`.
pub(crate) fn by_name<'a>(records: &'a [Value], name: &str) -> Option<&'a Value> {
    records
        .iter()
        .find(|record| record["name"].as_str() == Some(name))
}

/// `^import-[0-9a-zA-Z]{17}$` — the model's `ImportID` pattern (length 24..24).
pub(crate) fn is_import_id(value: &str) -> bool {
    value.len() == 24
        && value.starts_with("import-")
        && value[7..].chars().all(|c| c.is_ascii_alphanumeric())
}

/// What one sheet places: the summary counts per part, the wave names, and each application
/// with its description and the name of the wave it must sit in.
struct Placed {
    waves: (i64, i64),
    applications: (i64, i64),
    servers: (i64, i64),
    wave_names: Vec<&'static str>,
    applications_placed: Vec<(&'static str, Option<&'static str>, Option<&'static str>)>,
}

/// The class a sheet spans: how its headings are spelled (the template's own form, without
/// the namespace label, upper case, the application entity's full name), which columns it
/// carries and in which ORDER, how many rows it has, whether a row repeats a name, whether a
/// value is quoted, and whether it carries a column the template does not publish. The
/// recorded one-row sheet `mgn:wave:name,mgn:app:name,mgn:app:description` is the first row.
fn sheet_cases() -> Vec<(&'static str, &'static str, Placed)> {
    vec![
        (
            "the template's own headings, one row",
            "mgn:wave:name,mgn:app:name,mgn:app:description\n\
             cutover-wave,billing,the billing application\n",
            Placed {
                waves: (1, 0),
                applications: (1, 0),
                servers: (0, 0),
                wave_names: vec!["cutover-wave"],
                applications_placed: vec![(
                    "billing",
                    Some("the billing application"),
                    Some("cutover-wave"),
                )],
            },
        ),
        (
            "headings without the namespace label, in another column order",
            "app:name,wave:name\nbilling,cutover-wave\n",
            Placed {
                waves: (1, 0),
                applications: (1, 0),
                servers: (0, 0),
                wave_names: vec!["cutover-wave"],
                applications_placed: vec![("billing", None, Some("cutover-wave"))],
            },
        ),
        (
            "upper-case headings and the application entity's full name",
            "MGN:WAVE:NAME,MGN:APPLICATION:NAME\ncutover-wave,billing\n",
            Placed {
                waves: (1, 0),
                applications: (1, 0),
                servers: (0, 0),
                wave_names: vec!["cutover-wave"],
                applications_placed: vec![("billing", None, Some("cutover-wave"))],
            },
        ),
        (
            "a column the template does not publish is ignored",
            "mgn:wave:name,owner\ncutover-wave,the migration team\n",
            Placed {
                waves: (1, 0),
                applications: (0, 0),
                servers: (0, 0),
                wave_names: vec!["cutover-wave"],
                applications_placed: vec![],
            },
        ),
        (
            "a wave description column",
            "mgn:wave:name,mgn:wave:description\ncutover-wave,the first wave\n",
            Placed {
                waves: (1, 0),
                applications: (0, 0),
                servers: (0, 0),
                wave_names: vec!["cutover-wave"],
                applications_placed: vec![],
            },
        ),
        (
            "several rows, two waves, a quoted value carrying a separator",
            "mgn:wave:name,mgn:app:name,mgn:app:description\n\
             cutover-wave,billing,\"billing, and invoicing\"\n\
             cutover-wave,search,\n\
             pilot-wave,reporting,reports\n",
            Placed {
                waves: (2, 0),
                applications: (3, 0),
                servers: (0, 0),
                wave_names: vec!["cutover-wave", "pilot-wave"],
                applications_placed: vec![
                    ("billing", Some("billing, and invoicing"), Some("cutover-wave")),
                    ("search", None, Some("cutover-wave")),
                    ("reporting", Some("reports"), Some("pilot-wave")),
                ],
            },
        ),
        (
            "a blank row between rows places nothing of its own",
            "mgn:wave:name,mgn:app:name\ncutover-wave,billing\n\n",
            Placed {
                waves: (1, 0),
                applications: (1, 0),
                servers: (0, 0),
                wave_names: vec!["cutover-wave"],
                applications_placed: vec![("billing", None, Some("cutover-wave"))],
            },
        ),
        (
            "a row carrying only an application places it in no wave",
            "mgn:app:name,mgn:app:description\nbilling,standalone\n",
            Placed {
                waves: (0, 0),
                applications: (1, 0),
                servers: (0, 0),
                wave_names: vec![],
                applications_placed: vec![("billing", Some("standalone"), None)],
            },
        ),
    ]
}

/// RULE: the sheet's rows are placed by name — the task answers 202 with the counts of what
/// it created, echoing the object it was pointed at — and the waves and applications it
/// placed are the ones a later read of this service reports, with each application in the
/// wave its own row named.
#[tokio::test]
async fn an_import_places_the_sheet_it_is_pointed_at() {
    for (case, sheet, expected) in sheet_cases() {
        let emulator = Imports::new().await;
        emulator.stage(SHEET_KEY, sheet).await;
        let task = emulator.started(case, SHEET_KEY, json!({})).await;

        let import_id = task["importID"].as_str().unwrap_or_default();
        assert!(
            is_import_id(import_id),
            "case {case:?}: expected an importID matching ^import-[0-9a-zA-Z]{{17}}$, got \
             {import_id:?}"
        );
        assert_eq!(
            task["arn"].as_str(),
            Some(
                format!("arn:aws:mgn:{REGION}:000000000000:import/{import_id}").as_str()
            ),
            "case {case:?}: the task must carry its own ARN, got {:?}",
            task["arn"]
        );
        assert_eq!(
            (
                task["s3BucketSource"]["s3Bucket"].as_str(),
                task["s3BucketSource"]["s3Key"].as_str(),
            ),
            (Some(BUCKET), Some(SHEET_KEY)),
            "case {case:?}: the task must echo the object it was pointed at, got {:?}",
            task["s3BucketSource"]
        );
        assert!(
            RUNNING_STATUSES.contains(&task["status"].as_str().unwrap_or_default()),
            "case {case:?}: a task a caller reads straight after starting it is still \
             running, got {:?}",
            task["status"]
        );

        let summary = task["summary"].clone();
        assert_eq!(
            counts(&summary, "waves"),
            expected.waves,
            "case {case:?}: expected waves {:?}, got {summary:?}",
            expected.waves
        );
        assert_eq!(
            counts(&summary, "applications"),
            expected.applications,
            "case {case:?}: expected applications {:?}, got {summary:?}",
            expected.applications
        );
        assert_eq!(
            counts(&summary, "servers"),
            expected.servers,
            "case {case:?}: expected servers {:?}, got {summary:?}",
            expected.servers
        );

        // The records the import placed are read back through this service's own listings.
        let waves = emulator.waves().await;
        let names: Vec<&str> = waves
            .iter()
            .filter_map(|wave| wave["name"].as_str())
            .collect();
        assert_eq!(
            names, expected.wave_names,
            "case {case:?}: expected the waves {:?}, got {names:?}",
            expected.wave_names
        );
        let applications = emulator.applications().await;
        assert_eq!(
            applications.len(),
            expected.applications_placed.len(),
            "case {case:?}: expected {} applications, got {applications:?}",
            expected.applications_placed.len()
        );
        for (name, description, wave_name) in &expected.applications_placed {
            let placed = by_name(&applications, name).unwrap_or_else(|| {
                panic!("case {case:?}: the application {name:?} is not in {applications:?}")
            });
            assert_eq!(
                placed["description"].as_str(),
                *description,
                "case {case:?}: application {name:?} expected description {description:?}, got \
                 {placed:?}"
            );
            let expected_wave_id = wave_name.and_then(|wave_name| {
                by_name(&waves, wave_name).and_then(|wave| wave["waveID"].as_str())
            });
            assert_eq!(
                placed["waveID"].as_str(),
                expected_wave_id,
                "case {case:?}: application {name:?} expected to sit in {wave_name:?}, got {placed:?}"
            );
        }
    }
}

/// RULE: a task settles from running to `SUCCEEDED` — reporting the instant it ended and a
/// complete progress — an import that placed every row reports no errors, and a listing
/// reports the task whether or not the request filters for it.
#[tokio::test]
async fn an_import_settles_succeeded_and_reports_no_errors() {
    let emulator = Imports::new().await;
    emulator
        .stage(
            SHEET_KEY,
            "mgn:wave:name,mgn:app:name,mgn:app:description\n\
             cutover-wave,billing,the billing application\n",
        )
        .await;
    let task = emulator
        .started("one settling import", SHEET_KEY, json!({"tags": {"team": "migration"}}))
        .await;
    let import_id = task["importID"].as_str().expect("the task carries an id").to_string();
    assert_eq!(
        task["tags"]["team"].as_str(),
        Some("migration"),
        "the task reports the tags the request carried, got {:?}",
        task["tags"]
    );
    assert_eq!(
        task["endDateTime"].as_str(),
        None,
        "a running import has not ended, got {:?}",
        task["endDateTime"]
    );

    let settled = emulator.settled("one settling import", &import_id).await;
    assert_eq!(
        settled["status"].as_str(),
        Some("SUCCEEDED"),
        "an import that placed its sheet settles SUCCEEDED, got {settled:?}"
    );
    assert_eq!(
        settled["progressPercentage"].as_f64(),
        Some(100.0),
        "a settled import has done all of its work, got {settled:?}"
    );
    assert!(
        settled["endDateTime"].as_str().is_some(),
        "a settled import reports the instant it ended, got {settled:?}"
    );
    assert_eq!(
        counts(&settled["summary"], "waves"),
        (1, 0),
        "the settled task reports what it placed, got {settled:?}"
    );

    let errors = emulator.list_import_errors(&import_id).await;
    assert_eq!(
        errors["items"].as_array().map(Vec::len),
        Some(0),
        "an import that placed every row reports no errors, got {errors:?}"
    );

    // The unfiltered listing reports the same one import.
    let listed = emulator.list_imports(&json!({})).await;
    let ids: Vec<&str> = listed["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["importID"].as_str())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        ids,
        vec![import_id.as_str()],
        "the unfiltered listing reports the account's imports, got {listed:?}"
    );
}

/// RULE: a repeat under a token an import was already started with is about THAT import — the
/// same arguments answer the first import's id and start nothing, different arguments are
/// refused `ConflictException` with AWS's fixed sentence for an inconsistent idempotent
/// request — and an `importID` or a `nextToken` this service never issued is refused
/// `ValidationException`.
#[tokio::test]
async fn an_idempotent_replay_is_about_the_first_import() {
    /// The sentence AWS words an idempotent request whose arguments disagree with the ones
    /// its token was first used with: wholly fixed text, with no variable part.
    const INCONSISTENT: &str =
        "Arguments on this idempotent request are inconsistent with arguments used in previous \
         request(s).";
    const OTHER_KEY: &str = "plan/second.csv";
    let token = "a-client-token";

    let emulator = Imports::new().await;
    emulator
        .stage(SHEET_KEY, "mgn:wave:name\ncutover-wave\n")
        .await;
    emulator.stage(OTHER_KEY, "mgn:wave:name\npilot-wave\n").await;

    let first = emulator
        .started("the first call", SHEET_KEY, json!({"clientToken": token}))
        .await;
    let first_id = first["importID"].as_str().expect("an id").to_string();

    // The same token with a DIFFERENT source is a different request reusing the token.
    let (status, body) = emulator
        .start(OTHER_KEY, json!({"clientToken": token}))
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (409, "ConflictException"),
        "the same token with another source must be 409 ConflictException, got {status} with \
         {body:?}"
    );
    assert_eq!(
        body["message"].as_str(),
        Some(INCONSISTENT),
        "the refusal must carry AWS's fixed sentence, got {:?}",
        body["message"]
    );

    // It started nothing: the account still holds the one import, and the second sheet's
    // wave was never placed.
    let listed = emulator.list_imports(&json!({})).await;
    assert_eq!(
        listed["items"].as_array().map(Vec::len),
        Some(1),
        "a refused repeat starts no import, got {listed:?}"
    );
    let waves = emulator.waves().await;
    assert!(
        by_name(&waves, "pilot-wave").is_none(),
        "a refused repeat places nothing, got {waves:?}"
    );

    // The same token with the ORIGINAL source is a retry of the call that started it.
    let replayed = emulator
        .started("the replay", SHEET_KEY, json!({"clientToken": token}))
        .await;
    assert_eq!(
        replayed["importID"].as_str(),
        Some(first_id.as_str()),
        "a replay answers the first import's id, got {replayed:?}"
    );
    let listed = emulator.list_imports(&json!({})).await;
    assert_eq!(
        listed["items"].as_array().map(Vec::len),
        Some(1),
        "a replay starts no second import, got {listed:?}"
    );

    // A cursor and an id this service never issued are refused rather than served: the
    // cursor is a value of the request this service will not act on, while the id ADDRESSES
    // a resource the account holds none of, so each row states the refusal it is answered
    // with.
    let rows: &[(&str, &str, Value, u16, &str, String)] = &[
        (
            "a nextToken this service never issued",
            "ListImports",
            json!({"nextToken": "not-a-token-this-service-issued"}),
            400,
            "ValidationException",
            "Validation failed".to_string(),
        ),
        (
            "an importID no import was started under",
            "ListImportErrors",
            json!({"importID": "import-00000000000000000"}),
            404,
            "ResourceNotFoundException",
            "Import with Id: 'import-00000000000000000' was not found".to_string(),
        ),
    ];
    for (case, operation, request, expected_status, expected_code, expected_message) in rows {
        let (status, body) = emulator.call(operation, request).await;
        assert_eq!(
            (status, error_code(&body)),
            (*expected_status, *expected_code),
            "case {case:?}: expected {expected_status} {expected_code}, got {status} with \
             {body:?}"
        );
        assert_eq!(
            body["message"].as_str(),
            Some(expected_message.as_str()),
            "case {case:?}: expected the sentence {expected_message:?}, got {:?}",
            body["message"]
        );
    }
}

/// RULE: a row naming a record the account already holds changes THAT record in place — the
/// id it was created under does not change — and the task counts it as modified rather than
/// created.
#[tokio::test]
async fn a_reimported_row_modifies_the_same_records_in_place() {
    let emulator = Imports::new().await;
    emulator
        .stage(
            SHEET_KEY,
            "mgn:wave:name,mgn:wave:description,mgn:app:name,mgn:app:description\n\
             cutover-wave,the first wave,billing,the billing application\n",
        )
        .await;
    emulator.started("the first import", SHEET_KEY, json!({})).await;
    let applications = emulator.applications().await;
    let first = by_name(&applications, "billing")
        .cloned()
        .expect("the first import places the application");

    // The SAME sheet again changes nothing, so it creates nothing and modifies nothing.
    let unchanged = emulator.started("the same sheet again", SHEET_KEY, json!({})).await;
    assert_eq!(
        (
            counts(&unchanged["summary"], "waves"),
            counts(&unchanged["summary"], "applications"),
        ),
        ((0, 0), (0, 0)),
        "re-importing an unchanged sheet places nothing new, got {unchanged:?}"
    );

    // An exported sheet edited in place: the same names, new descriptions and another wave.
    emulator
        .stage(
            SHEET_KEY,
            "mgn:wave:name,mgn:wave:description,mgn:app:name,mgn:app:description\n\
             pilot-wave,the pilot wave,billing,\"the billing application, rewritten\"\n",
        )
        .await;
    let modified = emulator.started("the edited sheet", SHEET_KEY, json!({})).await;
    assert_eq!(
        counts(&modified["summary"], "applications"),
        (0, 1),
        "an edited row modifies the application it names, got {modified:?}"
    );
    assert_eq!(
        counts(&modified["summary"], "waves"),
        (1, 0),
        "the row's new wave name mints a wave, got {modified:?}"
    );

    let applications = emulator.applications().await;
    let after = by_name(&applications, "billing")
        .cloned()
        .expect("the application is still placed");
    assert_eq!(
        after["applicationID"].as_str(),
        first["applicationID"].as_str(),
        "the SAME application carries the edit, got {after:?} after {first:?}"
    );
    assert_eq!(
        after["description"].as_str(),
        Some("the billing application, rewritten"),
        "the application carries the row's new description, got {after:?}"
    );
    let waves = emulator.waves().await;
    let moved_to = by_name(&waves, "pilot-wave").and_then(|wave| wave["waveID"].as_str());
    assert_eq!(
        after["waveID"].as_str(),
        moved_to,
        "the application sits in the wave its row now names, got {after:?}"
    );
}

/// RULE: what the import could not place is reported as an error of that row, and an import
/// whose sheet could not be read at all places nothing and settles `FAILED` — while a sheet
/// whose rows were placed settles `SUCCEEDED` even where one row failed.
#[tokio::test]
async fn an_import_reports_what_it_could_not_place() {
    const MISSING_KEY: &str = "inventory/missing.csv";
    const UNREADABLE_KEY: &str = "inventory/not-a-sheet.csv";
    const UNKNOWN_SERVER: &str = "s-0123456789abcdefg";
    const KNOWN_SERVER: &str = "s-abcdefghijklmnopq";

    let emulator = Imports::new().await;
    emulator.register_source_server(KNOWN_SERVER);
    // A sheet naming one source server the account holds and one it does not.
    emulator
        .stage(
            SHEET_KEY,
            &format!(
                "mgn:wave:name,mgn:app:name,mgn:server:id\n\
                 cutover-wave,billing,{KNOWN_SERVER}\n\
                 cutover-wave,search,{UNKNOWN_SERVER}\n"
            ),
        )
        .await;
    // A file that is no inventory sheet at all: its header names no published column.
    emulator
        .stage(UNREADABLE_KEY, "server,ip\nweb-1,10.0.0.1\n")
        .await;

    let partly = emulator.started("one unregistered server", SHEET_KEY, json!({})).await;
    let partly_id = partly["importID"].as_str().expect("an id").to_string();
    assert_eq!(
        counts(&partly["summary"], "servers"),
        (0, 1),
        "the registered source server is mapped to its application, got {partly:?}"
    );
    let no_sheet = emulator.started("a file that is no sheet", UNREADABLE_KEY, json!({})).await;
    let no_sheet_id = no_sheet["importID"].as_str().expect("an id").to_string();
    // The object store holds nothing at this address, which is what the import reports.
    let absent = emulator.started("an object that is not there", MISSING_KEY, json!({})).await;
    let absent_id = absent["importID"].as_str().expect("an id").to_string();

    // The rows that COULD be placed are placed, whatever else the sheet named.
    let applications = emulator.applications().await;
    assert_eq!(
        applications.len(),
        2,
        "both of the sheet's applications are placed, got {applications:?}"
    );

    let settled = emulator.settled("one unregistered server", &partly_id).await;
    assert_eq!(
        settled["status"].as_str(),
        Some("SUCCEEDED"),
        "an import that placed its rows settles SUCCEEDED, got {settled:?}"
    );
    let errors = emulator.list_import_errors(&partly_id).await;
    let items = errors["items"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        items.len(),
        1,
        "exactly the unregistered server's row is reported, got {errors:?}"
    );
    assert_eq!(
        (
            items[0]["errorType"].as_str(),
            items[0]["errorData"]["rowNumber"].as_i64(),
            items[0]["errorData"]["sourceServerID"].as_str(),
        ),
        (Some("VALIDATION_ERROR"), Some(3), Some(UNKNOWN_SERVER)),
        "the error names its kind, its row and the source server the row named, got {errors:?}"
    );
    assert!(
        items[0]["errorData"]["rawError"]
            .as_str()
            .is_some_and(|raw| raw.contains(UNKNOWN_SERVER)),
        "the error says what went wrong with that row, got {errors:?}"
    );

    for (case, import_id) in [
        ("a file that is no sheet", &no_sheet_id),
        ("an object that is not there", &absent_id),
    ] {
        let settled = emulator.settled(case, import_id).await;
        assert_eq!(
            settled["status"].as_str(),
            Some("FAILED"),
            "case {case:?}: an import that placed nothing settles FAILED, got {settled:?}"
        );
        assert_eq!(
            counts(&settled["summary"], "waves"),
            (0, 0),
            "case {case:?}: such an import places nothing, got {settled:?}"
        );
        let errors = emulator.list_import_errors(import_id).await;
        let items = errors["items"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            items.len(),
            1,
            "case {case:?}: the import reports the one failure that stopped it, got {errors:?}"
        );
        assert_eq!(
            items[0]["errorData"]["rowNumber"].as_i64(),
            Some(0),
            "case {case:?}: a failure of the whole import is about no row, got {errors:?}"
        );
    }
}

/// RULE: the account gate is evaluated ahead of every other check of these operations, so an
/// account that is not initialized is told so rather than being told about an object, a token
/// or an id.
///
/// The account this emulator serves is one it presents as initialized, so the precondition is
/// established through the one seam this target withdraws an initialization with
/// (`Imports::withdraw_initialization`), which asserts it before the refusal is read.
#[tokio::test]
async fn the_import_operations_refuse_an_uninitialized_account() {
    let uninitialized = Imports::fresh().await;
    uninitialized.withdraw_initialization();

    let rows: &[(&str, &str, Value)] = &[
        (
            "StartImport",
            "StartImport",
            json!({"s3BucketSource": {"s3Bucket": BUCKET, "s3Key": SHEET_KEY}}),
        ),
        ("ListImports", "ListImports", json!({})),
        (
            "ListImportErrors",
            "ListImportErrors",
            json!({"importID": "import-00000000000000000"}),
        ),
    ];
    for (case, operation, request) in rows {
        let (status, body) = uninitialized.call(operation, request).await;
        assert_eq!(
            (status, error_code(&body)),
            (400, "UninitializedAccountException"),
            "case {case:?}: expected 400 UninitializedAccountException, got {status} with {body:?}"
        );
        assert_eq!(
            body["message"].as_str(),
            Some("Account not initialized"),
            "case {case:?}: expected this service's fixed sentence, got {:?}",
            body["message"]
        );
    }
}

/// RULE: the account gate refuses every account this service is not initialized in — the
/// account this emulator SERVES until `InitializeService` has run for it included — and
/// answers the operation's own contract once it has, while an account this emulator cannot
/// initialize stays refused.
///
/// The rows differ along what the rule generalises over: which gated entry point of the
/// import flow is called (the import itself, the two reads of it, and the wave and
/// application creates an import's rows place), the form of the request (members present or
/// absent, an id nothing holds), and whether the request names the served account explicitly,
/// names none at all, or names an account this emulator does not serve.
#[tokio::test]
async fn the_import_flow_runs_once_the_served_account_is_initialized() {
    let emulator = Imports::new().await;
    emulator.stage(SHEET_KEY, "mgn:wave:name\nfirst-wave\n").await;

    // (case, operation, the request, the status the served account must be answered with,
    //  whether the operation's model carries an `accountID` member at all)
    let rows: Vec<(&str, &str, Value, u16, bool)> = vec![
        (
            "StartImport, the staged sheet",
            "StartImport",
            json!({"s3BucketSource": {"s3Bucket": BUCKET, "s3Key": SHEET_KEY}}),
            202,
            false,
        ),
        ("ListImports, no filters", "ListImports", json!({}), 200, false),
        (
            // The id names no import, so the served account gets this operation's own
            // refusal about the id — not the account gate's.
            "ListImportErrors, an id nothing holds",
            "ListImportErrors",
            json!({"importID": "import-00000000000000000"}),
            404,
            false,
        ),
        (
            "CreateWave, a fresh name",
            "CreateWave",
            json!({"name": "import-entry-wave"}),
            201,
            true,
        ),
        (
            "CreateApplication, a fresh name",
            "CreateApplication",
            json!({"name": "import-entry-app", "description": "placed by hand"}),
            201,
            true,
        ),
    ];

    for (case, operation, request, served_status, addresses_an_account) in &rows {
        // The account left to the signature, and the same account named explicitly: both are
        // the account this emulator serves, so both are served.
        let mut named = request.clone();
        named["accountID"] = json!(EMULATOR_ACCOUNT);
        let asked: Vec<(&str, Value)> = if *addresses_an_account {
            vec![("no accountID", request.clone()), ("the served account", named)]
        } else {
            vec![("no accountID", request.clone())]
        };
        for (names, body) in asked {
            let (status, answer) = emulator.call(operation, &body).await;
            assert_eq!(
                status, *served_status,
                "case {case:?} ({names}): the served account must be answered {served_status}, \
                 got {status} with {answer:?}"
            );
            assert_ne!(
                error_code(&answer),
                "UninitializedAccountException",
                "case {case:?} ({names}): the served account must never be told it is \
                 uninitialized, got {answer:?}"
            );
        }

        // An account this emulator does not serve is in no such position: nothing has
        // initialized it, and this emulator cannot, so it is refused.
        if !*addresses_an_account {
            continue;
        }
        let mut foreign = request.clone();
        foreign["accountID"] = json!(OTHER_ACCOUNT);
        let (status, answer) = emulator.call(operation, &foreign).await;
        assert_eq!(
            (status, error_code(&answer)),
            (400, "UninitializedAccountException"),
            "case {case:?}: an account this emulator does not serve must be refused, got \
             {status} with {answer:?}"
        );
    }
}

/// RULE: the whole import contract — the task the call answers, the state it places and the
/// refusal an idempotency token's reuse gets — runs on the first import of an account
/// `InitializeService` has just onboarded.
#[tokio::test]
async fn the_import_contract_runs_on_a_newly_initialized_account() {
    const FIRST_KEY: &str = "plan/first.csv";
    const OTHER_KEY: &str = "plan/second.csv";
    const TOKEN: &str = "an-idempotency-token";

    let emulator = Imports::new().await;
    emulator
        .stage(
            FIRST_KEY,
            "mgn:wave:name,mgn:app:name,mgn:app:description\n\
             cutover-wave,billing,the billing application\n",
        )
        .await;
    emulator
        .stage(
            OTHER_KEY,
            "mgn:wave:name,mgn:app:name\nsecond-wave,search\n",
        )
        .await;

    let case = "the first import of a newly initialized account";
    let task = emulator.started(case, FIRST_KEY, json!({"clientToken": TOKEN})).await;
    let import_id = task["importID"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: StartImport answered no importID: {task:?}"))
        .to_string();
    assert!(
        is_import_id(&import_id),
        "case {case:?}: the minted importID must be in the modelled shape, got {import_id:?}"
    );
    assert_eq!(
        (
            task["s3BucketSource"]["s3Bucket"].as_str(),
            task["s3BucketSource"]["s3Key"].as_str(),
        ),
        (Some(BUCKET), Some(FIRST_KEY)),
        "case {case:?}: the task echoes the object it was pointed at, got {task:?}"
    );

    let settled = emulator.settled(case, &import_id).await;
    assert_eq!(
        settled["status"].as_str(),
        Some("SUCCEEDED"),
        "case {case:?}: an import whose sheet was served settles SUCCEEDED, got {settled:?}"
    );
    assert_eq!(
        (
            counts(&settled["summary"], "waves"),
            counts(&settled["summary"], "applications"),
            counts(&settled["summary"], "servers"),
        ),
        ((1, 0), (1, 0), (0, 0)),
        "case {case:?}: the one row's wave and application are created, got {settled:?}"
    );
    let errors = emulator.list_import_errors(&import_id).await;
    assert_eq!(
        errors["items"].as_array().map(Vec::len),
        Some(0),
        "case {case:?}: an import that placed every row reports no errors, got {errors:?}"
    );

    // The records it placed are the ones this service's own listings report.
    let waves = emulator.waves().await;
    let wave_id = by_name(&waves, "cutover-wave")
        .and_then(|wave| wave["waveID"].as_str())
        .unwrap_or_else(|| panic!("case {case:?}: the import's wave is not listed: {waves:?}"))
        .to_string();
    let applications = emulator.applications().await;
    let placed = by_name(&applications, "billing")
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the import's application is not listed: {applications:?}")
        });
    assert_eq!(
        (placed["description"].as_str(), placed["waveID"].as_str()),
        (Some("the billing application"), Some(wave_id.as_str())),
        "case {case:?}: the application carries its row's description and sits in its row's \
         wave, got {placed:?}"
    );

    // The token's reuse with ANOTHER source is refused and starts nothing.
    let (status, refused) = emulator.start(OTHER_KEY, json!({"clientToken": TOKEN})).await;
    assert_eq!(
        (status, error_code(&refused)),
        (409, "ConflictException"),
        "case \"the token reused for another object\": expected the modelled conflict, got \
         {status} with {refused:?}"
    );
    assert_eq!(
        refused["message"].as_str(),
        Some(
            "Arguments on this idempotent request are inconsistent with arguments used in \
             previous request(s)."
        ),
        "case \"the token reused for another object\": expected AWS's fixed sentence, got {:?}",
        refused["message"]
    );
    let listed = emulator.list_imports(&json!({})).await;
    assert_eq!(
        listed["items"].as_array().map(Vec::len),
        Some(1),
        "case \"the token reused for another object\": no second import was started, got \
         {listed:?}"
    );

    // The token replayed UNCHANGED answers the first import.
    let replayed = emulator
        .started("the token replayed unchanged", FIRST_KEY, json!({"clientToken": TOKEN}))
        .await;
    assert_eq!(
        replayed["importID"].as_str(),
        Some(import_id.as_str()),
        "case \"the token replayed unchanged\": expected the first import's id, got {replayed:?}"
    );
}
