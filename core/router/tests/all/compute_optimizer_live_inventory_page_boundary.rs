// SPDX-License-Identifier: CC0-1.0

//! Paging a Compute Optimizer reader ACROSS a change to the inventory it sweeps, driven over
//! the wire of the assembled emulator.
//!
//! RULE: a paginated reader whose selected sequence is re-derived from another service's live
//! inventory on every call resumes at the RESOURCE its `nextToken` names rather than at a
//! POSITION in that sequence — so every resource the inventory held throughout the walk that
//! sorts at or after the resumed boundary is reported exactly once, whatever joined or left the
//! inventory between two pages, and a token whose resource the selection no longer holds names
//! no boundary of that result set, so it is refused rather than resolved against a sequence it
//! names no position in.
//!
//! A position cannot carry that: the sequence is rebuilt per call, so a resource leaving it
//! shifts every later position down and the next page skips a resource the walk never reported,
//! while one joining ahead of the cursor shifts them up and the next page repeats one.
//!
//! Only a cross-service suite can drive it: the sequences these readers page are swept from the
//! DB instances Amazon RDS holds and the Amazon EBS volumes Amazon EC2 holds, each with the
//! utilization published for it, so every service is mounted on ONE engine exactly as
//! `core/router/src/lib.rs` mounts them, each resource is created in the service that OWNS it,
//! and the change made between two pages is made through that owner too.
//!
//! The rows span what the rule generalises over: WHAT changed between the two pages (a resource
//! already reported leaving the inventory, one ahead of the boundary leaving, one joining behind
//! the boundary, one joining ahead of it, both at once, and nothing at all), crossed with the
//! page sizes that put the boundary in a different place — and the readers whose selection is
//! swept from another service's live inventory, so what is pinned is the rule rather than one
//! operation.
//!
//! Nothing here waits for a span: every condition a step depends on (a DB instance its owner
//! reports as running, a database the analysis has reached, one it no longer holds) is POLLED
//! until it holds or a deadline far past any transition these services owe passes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_smithy_types::DateTime;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudwatch_graniteserviceversion20100801::state as cloudwatch;
use service_com_amazonaws_computeoptimizer_computeoptimizerservice::state as compute_optimizer;
use service_com_amazonaws_ec2_amazonec2 as ec2;

/// The Region every request below is signed for: the SigV4 credential scope is what routes a
/// request and names the regional endpoint it addressed.
const REGION: &str = "us-east-1";

/// The one account this emulator presents, and so the account that owns every resource here.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The sentence this service answers a `nextToken` it cannot resume with, spelled out here
/// rather than imported from the implementation so a wrong wording cannot make this suite pass.
const INVALID_NEXT_TOKEN_MESSAGE: &str = "The value supplied for parameter nextToken is not valid.";

/// The Availability Zone the analysed volumes are in, and so the Region they are reported at.
const VOLUME_ZONE: &str = "us-east-1a";

/// What the DB instances below run: an engine and a DB instance class Amazon RDS offers, and a
/// size this service can compute a recommendation against.
const DB_ENGINE: &str = "postgres";
/// See [`DB_ENGINE`].
const DB_CLASS: &str = "db.m5.large";

/// The CloudWatch namespace Amazon RDS publishes a DB instance's utilization in, and the
/// dimension that identifies one instance's series in it (the Amazon RDS metrics reference).
const RDS_NAMESPACE: &str = "AWS/RDS";
/// See [`RDS_NAMESPACE`].
const DB_INSTANCE_DIMENSION: &str = "DBInstanceIdentifier";

/// How long a poll waits before looking again, and how long it keeps looking: a deadline far
/// past any transition the services here owe, so a step waits for the CONDITION it needs
/// instead of for a number of milliseconds.
const POLL_INTERVAL: Duration = Duration::from_millis(25);
/// See [`POLL_INTERVAL`].
const POLL_DEADLINE: Duration = Duration::from_secs(30);

/// The DB instances every walk below starts over, in the order their identifiers sort — which
/// is the order this reader reports and pages them in.
const DATABASES: &[&str] = &["walk-a", "walk-b", "walk-c", "walk-d"];

/// A DB instance ARN as Amazon RDS mints it:
/// `arn:aws:rds:{region}:{accountId}:db:{resourceName}`.
fn db_arn(identifier: &str) -> String {
    format!("arn:aws:rds:{REGION}:{ACCOUNT}:db:{identifier}")
}

/// An Amazon EBS volume ARN as this service reports one:
/// `arn:aws:ec2:{region}:{accountId}:volume/{volumeId}`.
fn volume_arn(volume_id: &str) -> String {
    format!("arn:aws:ec2:{REGION}:{ACCOUNT}:volume/{volume_id}")
}

/// One row of the table: what happens to the swept inventory between the first page of a walk
/// and the page that resumes it.
struct Change {
    /// What this row varies, for the assertion messages.
    case: &'static str,
    /// The DB instance DELETED between the two pages, if any. Never the one the token names —
    /// that case is a refusal, pinned by
    /// [`a_token_naming_a_database_the_inventory_no_longer_holds_is_refused`].
    delete: Option<&'static str>,
    /// The DB instance CREATED between the two pages, if any. `walk-aa` sorts behind every
    /// boundary the page sizes below resume at, `walk-e` ahead of all of them.
    create: Option<&'static str>,
}

/// The changes an inventory can undergo mid-walk: a member of the reported prefix leaving, a
/// member ahead of the boundary leaving, a new member joining behind the boundary, one joining
/// ahead of it, both at once, and the control row where nothing changes at all.
fn changes() -> Vec<Change> {
    vec![
        Change {
            case: "nothing changes between the pages",
            delete: None,
            create: None,
        },
        Change {
            case: "a database already reported leaves the inventory",
            delete: Some("walk-a"),
            create: None,
        },
        Change {
            case: "a database ahead of the boundary leaves the inventory",
            delete: Some("walk-d"),
            create: None,
        },
        Change {
            case: "a database sorting behind the boundary joins the inventory",
            delete: None,
            create: Some("walk-aa"),
        },
        Change {
            case: "a database sorting ahead of the boundary joins the inventory",
            delete: None,
            create: Some("walk-e"),
        },
        Change {
            case: "one leaves the reported prefix while another joins ahead of the boundary",
            delete: Some("walk-a"),
            create: Some("walk-e"),
        },
    ]
}

/// A WALK IS ANCHORED TO THE RESOURCE ITS TOKEN NAMES: whatever the swept inventory does
/// between two pages, the resumed page starts at exactly the database the token named, so every
/// database the inventory kept from the boundary onward is reported, and none is reported twice.
///
/// Asserted over the table of changes above crossed with the page sizes that put the boundary
/// at a different database — `maxResults=1` resumes at the second database of the walk,
/// `maxResults=2` at the third — so what is pinned is the rule rather than one deletion at one
/// page size.
#[tokio::test]
async fn a_resumed_database_walk_reports_every_database_the_inventory_kept() {
    for page_size in [1_usize, 2] {
        for change in changes() {
            let case = format!("{} / maxResults={page_size}", change.case);
            let (router, engine) = analysed_emulator().await;
            let mut held: Vec<String> = DATABASES.iter().map(|id| (*id).to_string()).collect();
            for identifier in &held {
                create_database(&router, &engine, identifier).await;
            }
            await_databases(&router, &case, &held).await;

            // The first page, and the token it hands out: the databases after it remain, so a
            // token must come with it.
            let first = read(
                &router,
                &case,
                "GetRDSDatabaseRecommendations",
                json!({"maxResults": page_size}),
            )
            .await;
            let reported_prefix: Vec<String> =
                held[..page_size].iter().map(|id| db_arn(id)).collect();
            assert_eq!(
                arns(&first, "rdsDBRecommendations"),
                reported_prefix,
                "case {case:?}: the first page must hold the first {page_size} analysed \
                 database(s), got {first}"
            );
            let mut token = first["nextToken"].as_str().map(ToString::to_string);
            assert!(
                token.is_some(),
                "case {case:?}: databases remain after the first page, so it must hand out a \
                 nextToken, got {first}"
            );
            // WHICH database the next page must start at: the one the first page stopped
            // before, read off the sequence as it stood when the token was minted.
            let boundary = held[page_size].clone();

            // The inventory changes, through the service that OWNS it.
            if let Some(gone) = change.delete {
                delete_database(&router, gone).await;
                held.retain(|identifier| identifier != gone);
            }
            if let Some(joined) = change.create {
                create_database(&router, &engine, joined).await;
                held.push(joined.to_string());
                held.sort();
            }
            await_databases(&router, &case, &held).await;

            // What the whole walk must have reported: the prefix the first page carried, and
            // then every database the inventory still holds from the boundary onward. A
            // database that joined BEHIND the boundary joined a part of the sequence this walk
            // has already passed, so it belongs to no page of it.
            let expected: Vec<String> = reported_prefix
                .iter()
                .cloned()
                .chain(
                    held.iter()
                        .filter(|identifier| **identifier >= boundary)
                        .map(|identifier| db_arn(identifier)),
                )
                .collect();

            let mut walked = arns(&first, "rdsDBRecommendations");
            let mut pages = 1_usize;
            while let Some(resume_at) = token.clone() {
                let body = read(
                    &router,
                    &case,
                    "GetRDSDatabaseRecommendations",
                    json!({"maxResults": page_size, "nextToken": resume_at}),
                )
                .await;
                walked.extend(arns(&body, "rdsDBRecommendations"));
                token = body["nextToken"].as_str().map(ToString::to_string);
                pages += 1;
                assert!(
                    pages <= expected.len() + 2,
                    "case {case:?}: the walk must terminate, reached {walked:?} in {pages} pages"
                );
            }

            assert_eq!(
                walked, expected,
                "case {case:?}: the walk must resume at {boundary:?} and report every database \
                 the inventory kept from there on, expected {expected:?}, got {walked:?}"
            );
            let mut once = walked.clone();
            once.sort();
            once.dedup();
            assert_eq!(
                once.len(),
                walked.len(),
                "case {case:?}: no database may be reported twice in one walk, got {walked:?}"
            );
        }
    }
}

/// A token naming a database the selection NO LONGER HOLDS names no boundary of this result
/// set, so the read is refused with the one sentence this service words for a `nextToken` it
/// cannot resume — never answered with a page starting somewhere else, and never with an empty
/// final page a client would read as "the walk is finished".
#[tokio::test]
async fn a_token_naming_a_database_the_inventory_no_longer_holds_is_refused() {
    let case = "the database the token names is deleted";
    let (router, engine) = analysed_emulator().await;
    let held: Vec<String> = DATABASES.iter().map(|id| (*id).to_string()).collect();
    for identifier in &held {
        create_database(&router, &engine, identifier).await;
    }
    await_databases(&router, case, &held).await;

    let first = read(
        &router,
        case,
        "GetRDSDatabaseRecommendations",
        json!({"maxResults": 2}),
    )
    .await;
    let token = first["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a nextToken, got {first}"))
        .to_string();

    // The token names the third database; deleting it leaves the walk no boundary to resume at.
    let boundary = held[2].clone();
    delete_database(&router, &boundary).await;
    let kept: Vec<String> = held
        .iter()
        .filter(|identifier| **identifier != boundary)
        .cloned()
        .collect();
    await_databases(&router, case, &kept).await;

    let (status, body) = call(
        &router,
        "GetRDSDatabaseRecommendations",
        json!({"maxResults": 2, "nextToken": token}),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: a token naming a database the selection no longer holds must be \
         refused, got {status}: {body}"
    );
    assert_eq!(
        error_code(&body),
        "InvalidParameterValueException",
        "case {case:?}: expected InvalidParameterValueException, got {body}"
    );
    assert_eq!(
        body["message"].as_str().unwrap_or_default(),
        INVALID_NEXT_TOKEN_MESSAGE,
        "case {case:?}: expected the one sentence this service refuses such a value with, got \
         {body}"
    );
    assert!(
        body["rdsDBRecommendations"].is_null(),
        "case {case:?}: a refused read reports no page at all, got {body}"
    );
}

/// The volumes the sibling walk below is taken over, in the order their ids sort.
const VOLUMES: &[&str] = &[
    "vol-0a1b2c3d4e5f6a001",
    "vol-0a1b2c3d4e5f6a002",
    "vol-0a1b2c3d4e5f6a003",
    "vol-0a1b2c3d4e5f6a004",
];

/// THE SAME RULE AT ANOTHER READER OVER ANOTHER SERVICE'S LIVE INVENTORY: the Amazon EBS volume
/// reader sweeps the volumes Amazon EC2 holds on every call, so its walk is anchored to the
/// volume its token names too — a volume leaving the inventory between two pages shifts no
/// page, and the volumes from the boundary onward are all reported.
#[tokio::test]
async fn the_sibling_volume_walk_is_anchored_to_the_volume_its_token_names() {
    let case = "a reported volume leaves the inventory mid-walk";
    let (router, engine) = analysed_emulator().await;
    for volume_id in VOLUMES {
        register_volume(&engine, volume_id);
    }

    let first = read(
        &router,
        case,
        "GetEBSVolumeRecommendations",
        json!({"maxResults": 2}),
    )
    .await;
    let reported_prefix: Vec<String> = VOLUMES[..2].iter().map(|id| volume_arn(id)).collect();
    assert_eq!(
        arns(&first, "volumeRecommendations"),
        reported_prefix,
        "case {case:?}: the first page must hold the first two analysed volumes, got {first}"
    );
    let mut token = first["nextToken"].as_str().map(ToString::to_string);
    assert!(
        token.is_some(),
        "case {case:?}: volumes remain after the first page, so it must hand out a nextToken, \
         got {first}"
    );

    // The volume the first page reported first is taken back by its owner. The fixture writes
    // these records into Amazon EC2's own store, so it takes one back there too: what the rule
    // is about is a volume the inventory no longer holds.
    withdraw_volume(&engine, VOLUMES[0]);

    let expected: Vec<String> = reported_prefix
        .iter()
        .cloned()
        .chain(VOLUMES[2..].iter().map(|id| volume_arn(id)))
        .collect();
    let mut walked = arns(&first, "volumeRecommendations");
    let mut pages = 1_usize;
    while let Some(resume_at) = token.clone() {
        let body = read(
            &router,
            case,
            "GetEBSVolumeRecommendations",
            json!({"maxResults": 2, "nextToken": resume_at}),
        )
        .await;
        walked.extend(arns(&body, "volumeRecommendations"));
        token = body["nextToken"].as_str().map(ToString::to_string);
        pages += 1;
        assert!(
            pages <= expected.len() + 2,
            "case {case:?}: the walk must terminate, reached {walked:?} in {pages} pages"
        );
    }
    assert_eq!(
        walked, expected,
        "case {case:?}: the walk must resume at the volume its token named, expected \
         {expected:?}, got {walked:?}"
    );
}

/// The `resourceArn`-shaped identity of every item a page carries, in the order reported: the
/// member each of these readers names its resource by.
fn arns(body: &Value, items: &str) -> Vec<String> {
    body[items]
        .as_array()
        .unwrap_or_else(|| panic!("expected a list of {items}, got {body}"))
        .iter()
        .map(|item| {
            for member in ["resourceArn", "volumeArn"] {
                if let Some(value) = item[member].as_str() {
                    return value.to_string();
                }
            }
            panic!("expected every item of {items} to name its resource, got {item}")
        })
        .collect()
}

/// Read one page, asserting the call was accepted.
async fn read(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: Value,
) -> Value {
    let (status, body) = call(router, operation, request.clone()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from {operation} {request}, got {status}: {body}"
    );
    body
}

/// Wait until the analysed databases of this account are exactly `wanted`, by LOOKING AGAIN
/// until they are: a DB instance is analysed once its owner reports it running and the
/// utilization published for it is in the look-back window, and a deleted one leaves the
/// answer once its owner stops reporting it running. Both are transitions Amazon RDS's own
/// clock owes, so the condition is polled rather than slept for — and each look asks Amazon
/// RDS itself first, which is both what materialises the transitions its clock has made due
/// and proof that the databases analysed are ones their owner reports.
async fn await_databases(router: &MultiServiceRouter, case: &str, wanted: &[String]) {
    let wanted: Vec<String> = wanted.iter().map(|id| db_arn(id)).collect();
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, described) = call_rds(router, "DescribeDBInstances", &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: Amazon RDS must report its own inventory, got {status}: {described}"
        );
        let body = read(router, case, "GetRDSDatabaseRecommendations", json!({})).await;
        let reported = arns(&body, "rdsDBRecommendations");
        if reported == wanted {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the analysed databases to be {wanted:?}, got {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Create one DB instance over Amazon RDS's own wire and publish the `AWS/RDS` utilization the
/// analysis reads for it. The caller waits for the analysis to reach it
/// ([`await_databases`]).
async fn create_database(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    identifier: &str,
) {
    let (status, body) = call_rds(
        router,
        "CreateDBInstance",
        &[
            ("DBInstanceIdentifier", identifier.to_string()),
            ("Engine", DB_ENGINE.to_string()),
            ("DBInstanceClass", DB_CLASS.to_string()),
            ("MultiAZ", "false".to_string()),
            ("AllocatedStorage", "100".to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "creating {identifier}: expected 200, got {status}: {body}"
    );
    // `AWS/RDS` is a namespace AWS reserves for the service that owns the metric, so the
    // utilization analysed here is seeded the way Amazon RDS publishes it — one hour ago, inside
    // the look-back window every read below analyses.
    seed_series(
        engine,
        RDS_NAMESPACE,
        "CPUUtilization",
        &[(DB_INSTANCE_DIMENSION, identifier)],
        Some("Percent"),
        cloudwatch::now_secs() - 3_600.0,
        &[20.0],
    );
}

/// Delete one DB instance over Amazon RDS's own wire. The caller waits for the analysis to
/// stop reporting it ([`await_databases`]).
async fn delete_database(router: &MultiServiceRouter, identifier: &str) {
    let (status, body) = call_rds(
        router,
        "DeleteDBInstance",
        &[
            ("DBInstanceIdentifier", identifier.to_string()),
            ("SkipFinalSnapshot", "true".to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "deleting {identifier}: expected 200, got {status}: {body}"
    );
}

/// One Amazon EBS volume of the account's own Amazon EC2 inventory, with the utilization
/// published for it in the CloudWatch metric store: a volume becomes an analysed resource once
/// Amazon EC2 holds it and the account has published utilization for it, so both stores hold
/// what they own.
///
/// The record is Amazon EC2's own ([`ec2::state::VolumeRecord`]), written straight into that
/// store: what this fixture needs is a volume the owning service holds, and the create path
/// that mints one is driven by the suites of that service.
fn register_volume(engine: &Arc<engine::InMemoryEngine>, volume_id: &str) {
    let now = cloudwatch::now_secs();
    {
        let state = ec2::state::service_state(&**engine).expect("the engine bears Amazon EC2's state");
        let mut store = state.lock();
        let view = ec2::state::VolumeView {
            volume_id: Some(volume_id.to_string()),
            owner_id: Some(ACCOUNT.to_string()),
            availability_zone: Some(VOLUME_ZONE.to_string()),
            volume_type: Some("gp3".to_string()),
            size: Some(100),
            iops: Some(3_000),
            throughput: Some(125),
            create_time: Some(DateTime::from_secs_f64(now)),
            ..Default::default()
        };
        store.volumes.insert(
            volume_id.to_string(),
            ec2::state::VolumeRecord::created(view, Instant::now()),
        );
    }
    // Amazon EBS publishes a volume's ops as a COUNT over the datapoint's period, under the
    // AWS-reserved namespace a client cannot publish into, so the series is seeded into the
    // store that owns it and read back through the recommendation.
    seed_series(
        engine,
        "AWS/EBS",
        "VolumeReadOps",
        &[("VolumeId", volume_id)],
        Some("Count"),
        now,
        &[60_000.0],
    );
}

/// Take one volume back out of Amazon EC2's inventory, the way a deleted volume leaves it: the
/// account no longer holds it, so no analysis of this endpoint sweeps it.
fn withdraw_volume(engine: &Arc<engine::InMemoryEngine>, volume_id: &str) {
    let state = ec2::state::service_state(&**engine).expect("the engine bears Amazon EC2's state");
    state.lock().volumes.remove(volume_id);
}

/// The emulator every walk above is taken on: Compute Optimizer, Amazon RDS, CloudWatch and
/// Amazon EC2 on ONE engine, with the account enrolled and the analysis its enrollment started
/// due.
async fn analysed_emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These callers sign nothing, so they must not be refused for it; the credential scope on
    // each request is what routes it and names its Region.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_computeoptimizer_computeoptimizerservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_rds_amazonrdsv19::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));

    opt_in(&router).await;
    // The analysis an enrollment starts is the gate every recommendation reader applies, so the
    // fixture moves the stored enrollment instant back instead of waiting for the clock to
    // reach the instant it comes due.
    make_analysis_due(&engine);
    (router, engine)
}

/// Opt the account in, which every reader above requires.
async fn opt_in(router: &MultiServiceRouter) {
    let (status, body) = call(
        router,
        "UpdateEnrollmentStatus",
        json!({"status": "Active", "includeMemberAccounts": false}),
    )
    .await;
    assert_eq!(status, 200, "opting in: expected 200, got {status}: {body}");
}

/// Make the analysis the account's enrollment started DUE, by moving the stored enrollment
/// instant back a span rather than sleeping for one: the condition is then true however fast or
/// loaded the host is, and nothing here depends on elapsed time.
fn make_analysis_due(engine: &Arc<engine::InMemoryEngine>) {
    let state = compute_optimizer::service_state(&**engine)
        .expect("the engine bears Compute Optimizer's state");
    let mut store = state.lock();
    let written = store
        .enrollment
        .last_updated_timestamp
        .as_ref()
        .map(DateTime::as_secs_f64)
        .expect("the account must be opted in before its analysis can be made due");
    store.enrollment.last_updated_timestamp = Some(DateTime::from_secs_f64(
        written - compute_optimizer::ANALYSIS_DELAY.as_secs_f64(),
    ));
}

/// Write datapoints straight into the CloudWatch metric store, the way the AWS service that
/// OWNS the metric writes them — the ONE seeder these Compute Optimizer suites share
/// ([`crate::compute_optimizer_boundary_paged_page_tail::seed_series`]), so two of them cannot
/// disagree about what utilization an analysed resource has published.
fn seed_series(
    engine: &Arc<engine::InMemoryEngine>,
    namespace: &str,
    metric_name: &str,
    dimensions: &[(&str, &str)],
    unit: Option<&str>,
    at_secs: f64,
    values: &[f64],
) {
    crate::compute_optimizer_boundary_paged_page_tail::seed_series(
        engine,
        namespace,
        metric_name,
        dimensions,
        unit,
        at_secs,
        values,
    );
}

/// Call one Compute Optimizer operation, answering the HTTP status and the parsed JSON body.
async fn call(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    let request = ::http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("compute-optimizer.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("ComputeOptimizerService.{operation}"))
        .header("authorization", credential_scope("compute-optimizer"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, parse(response.body()))
}

/// One Amazon RDS call: an `awsQuery` `POST /` whose body carries the `Action`, the API
/// `Version` and the request's parameters, as an SDK sends one.
async fn call_rds(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(&str, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2014-10-31");
    for (name, value) in params {
        body.push('&');
        body.push_str(name);
        body.push('=');
        // The ONE percent-encoder this test crate owns, so this suite's form body cannot
        // drift from the others'.
        body.push_str(&crate::query_wire::form_encode(value));
    }
    let request = ::http::Request::builder()
        .method("POST")
        .uri("https://rds.amazonaws.com/")
        .header("host", format!("rds.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", credential_scope("rds"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = String::from_utf8(response.body().to_vec()).expect("a UTF-8 response body");
    (status, body)
}

/// The SigV4 credential scope that routes a request to `signing_name` at [`REGION`]: the scope
/// is what names the service and the regional endpoint a request addressed.
fn credential_scope(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host;x-amz-target, Signature=not-verified"
    )
}

/// The parsed body of an answer, or `Null` for one that carries none.
fn parse(body: &[u8]) -> Value {
    if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(body).unwrap_or(Value::Null)
    }
}

/// The wire error code of an error answer, as `__type` carries it.
fn error_code(body: &Value) -> String {
    body["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}
