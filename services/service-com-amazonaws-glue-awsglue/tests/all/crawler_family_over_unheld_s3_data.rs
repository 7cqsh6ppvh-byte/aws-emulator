// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the whole crawler family a client reaches THROUGH a crawler whose
//! Amazon S3 target names data this emulator's own object store does not hold.
//!
//! The rule under test: `S3Target$Path` is "the path to the Amazon S3 target" — data another
//! service holds, which a LATER crawl walks — so `CreateCrawler` states no precondition that
//! the bucket behind such a path be one this account's object store serves and refuses nothing
//! for what that store answers about it, while the `Role` it does resolve is assumable whenever
//! the trust document this account's IAM holds for it admits the Glue service principal. A
//! create that satisfies that is admitted (HTTP 200) and the crawler is readable in `READY`,
//! after which the surface reached through it answers its own modelled behaviour: `StartCrawler`
//! walks the targets and leaves the crawler `RUNNING`, a second start while that crawl is in
//! flight is `CrawlerRunningException`, the finish the clock owes brings it back to `READY` with
//! the crawl it ran reported by `GetCrawler`, `ListCrawls` and `GetCrawlerMetrics` — and a crawl
//! whose target the object store does not serve is the crawl that FAILED, naming the target it
//! could not read, because what the create refuses nothing for is decided by the crawl.
//!
//! Glue, IAM and Amazon S3 are mounted on ONE engine the way `core/router/src/lib.rs` mounts
//! them, and the role every crawler runs as is created through IAM's own `CreateRole` and
//! `PutRolePolicy` — so each call here is the call a client makes against the assembled
//! emulator, with an object store there to answer and a role IAM really holds.
//!
//! The rows differ along what the targets name and the form the `Role` member names the role by:
//! a prefix of a bucket the store holds nothing under, the root of such a bucket, such a bucket
//! under another URI scheme, a target in one beside a target in a bucket the store does hold,
//! the same unheld bucket named twice, and a target carrying exclusions — each named with the
//! role's ARN or with its bare name in turn. The same rule over `UpdateCrawler`, over a bucket
//! the store refuses to let this caller read and with no object store mounted at all is driven
//! by [`crate::crawler_s3_target_resolution`]; the schedule surface of such a crawler by
//! [`crate::crawler_schedule_over_an_unheld_target`].
//!
//! The due instant a crawl's finish falls at is moved THROUGH THE STORE
//! ([`crate::crawler_runs::set_due_instant`]), so no transition here is slept for.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::{
    crawl_target_unreadable, CRAWLER_HISTORY_STATE_FAILED, CRAWLER_STATE_READY,
    CRAWLER_STATE_RUNNING, GLUE_SERVICE_PRINCIPAL, LAST_CRAWL_STATUS_FAILED,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::crawler_runs::{already_past, far_future, given_database, set_due_instant};
use crate::crawler_s3_target_resolution::{as_reported, s3_targets};
use crate::job_run_event_target_permission::iam;
use crate::wire::{call, emulator_on, error_code, error_message, ok, s3_client};

/// The role every crawler here runs as, created through IAM's own API.
const ROLE_NAME: &str = "glue-crawler-family-role";

/// A bucket this suite DOES create, so the object store serves it: the control target, which is
/// what makes the other rows about what that store answers rather than about the create judging
/// nothing at all.
const HELD_BUCKET: &str = "glue-crawler-family-held";

/// A bucket no call of this suite ever creates, so the object store answers that it holds no
/// bucket of that name — the ordinary case of a crawler registered before the data it crawls is
/// written, or over data another account holds.
const UNHELD_BUCKET: &str = "glue-crawler-family-unheld";

/// The database every crawler here writes its output into.
const DATABASE: &str = "crawler_family_db";

/// An emulator with Glue, IAM and Amazon S3 on one shared engine, holding [`HELD_BUCKET`] and
/// [`DATABASE`] and a role IAM reports Glue can assume — answering the engine (so a test can
/// make an owed crawl finish due without sleeping) and the role's ARN.
async fn emulator_with_a_role() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>, String) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = emulator_on(Arc::clone(&engine));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));

    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": GLUE_SERVICE_PRINCIPAL },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = iam(
        &router,
        "CreateRole",
        &format!("RoleName={ROLE_NAME}&AssumeRolePolicyDocument={trust}"),
    )
    .await;
    let role = created
        .split("<Arn>")
        .nth(1)
        .and_then(|rest| rest.split("</Arn>").next())
        .unwrap_or_else(|| panic!("CreateRole must answer the role's Arn, got {created}"))
        .to_string();

    // The calls a crawl of an Amazon S3 target makes against the data it walks: the listing of
    // the objects under the target and the read of each one. Granted so that what the crawl
    // reports is what the OBJECT STORE answered about the target rather than what the role's
    // own records withheld before it was asked.
    let reads_the_data = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ["s3:ListBucket", "s3:GetObject"],
            "Resource": "*",
        }],
    })
    .to_string();
    iam(
        &router,
        "PutRolePolicy",
        &format!(
            "RoleName={ROLE_NAME}&PolicyName=reads-the-data&PolicyDocument={reads_the_data}"
        ),
    )
    .await;

    s3_client(&router)
        .create_bucket()
        .bucket(HELD_BUCKET)
        .send()
        .await
        .unwrap_or_else(|error| panic!("the bucket {HELD_BUCKET} must be created, got {error:?}"));
    given_database(&router, DATABASE).await;

    (router, engine, role)
}

/// One row: what the crawler's targets name, which form its `Role` is named by, and the target
/// its crawl reports it could not read.
struct Row {
    /// What every assertion of the row reports.
    case: &'static str,
    /// The `Targets` the create sends.
    targets: Value,
    /// Whether `Role` names the role by its ARN; by its bare name otherwise. `Role` is "the IAM
    /// role or Amazon Resource Name (ARN) of an IAM role" (`CreateCrawler$Role`), so both name
    /// the same role.
    by_arn: bool,
    /// The target path the crawl of this row names in `LastCrawl.ErrorMessage`: the FIRST of its
    /// targets the object store does not serve.
    unreadable: String,
}

/// The rows, built once so every suite in this file drives the same table.
fn rows() -> Vec<Row> {
    let held = format!("s3://{HELD_BUCKET}/data/");
    let unheld = format!("s3://{UNHELD_BUCKET}/data/");
    let root = format!("s3://{UNHELD_BUCKET}");
    let under_s3a = format!("s3a://{UNHELD_BUCKET}/data/");
    let other = format!("s3://{UNHELD_BUCKET}/other/");
    let first = format!("s3://{UNHELD_BUCKET}/first/");
    let second = format!("s3://{UNHELD_BUCKET}/second/");
    vec![
        Row {
            // The recorded case: the client registers a crawler over a path nothing here wrote.
            case: "a prefix of a bucket the object store holds nothing under",
            targets: s3_targets(&[&unheld]),
            by_arn: true,
            unreadable: unheld.clone(),
        },
        Row {
            case: "the root of such a bucket",
            targets: s3_targets(&[&root]),
            by_arn: false,
            unreadable: root.clone(),
        },
        Row {
            case: "such a bucket named under the s3a scheme",
            targets: s3_targets(&[&under_s3a]),
            by_arn: true,
            unreadable: under_s3a.clone(),
        },
        Row {
            case: "a target in such a bucket beside one the object store holds",
            targets: s3_targets(&[&held, &other]),
            by_arn: false,
            unreadable: other.clone(),
        },
        Row {
            case: "the same unheld bucket named twice",
            targets: s3_targets(&[&first, &second]),
            by_arn: true,
            unreadable: first.clone(),
        },
        Row {
            case: "such a target carrying exclusions",
            targets: json!({
                "S3Targets": [{ "Path": unheld, "Exclusions": ["**/*.tmp"] }],
            }),
            by_arn: false,
            unreadable: unheld.clone(),
        },
    ]
}

/// The `Role` value a row sends: the role's ARN, or the bare name IAM holds it under.
fn role_value(arn: &str, by_arn: bool) -> String {
    if by_arn {
        arn.to_string()
    } else {
        ROLE_NAME.to_string()
    }
}

/// The `CreateCrawler` body of a crawler named `name`, running as `role`, over `targets`.
fn crawler_body(name: &str, role: &str, targets: &Value) -> Value {
    json!({
        "Name": name,
        "Role": role,
        "DatabaseName": DATABASE,
        "Targets": targets.clone(),
    })
}

/// The `Crawler` structure `GetCrawler` reports for `name`.
async fn reported_crawler(router: &MultiServiceRouter, name: &str) -> Value {
    ok(router, "GetCrawler", &json!({ "Name": name })).await["Crawler"].clone()
}

/// The `Crawls` `ListCrawls` reports for `name`, which must be present even when empty.
async fn listed_crawls(router: &MultiServiceRouter, name: &str) -> Vec<Value> {
    let body = ok(router, "ListCrawls", &json!({ "CrawlerName": name })).await;
    body.get("Crawls")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("ListCrawls must report a Crawls list, got {body}"))
        .clone()
}

/// Every row's create is admitted, and the crawler is readable in `READY` carrying the targets
/// it was sent and the role IAM holds — whichever form named it.
#[tokio::test]
async fn a_create_over_data_the_object_store_does_not_hold_is_admitted_and_ready() {
    let (router, _engine, role) = emulator_with_a_role().await;

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let name = format!("family-create-{index}");
        let (status, body) = call(
            &router,
            "CreateCrawler",
            &crawler_body(&name, &role_value(&role, row.by_arn), &row.targets),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the create to be admitted, got {status} with {body}"
        );

        let crawler = reported_crawler(&router, &name).await;
        assert_eq!(
            crawler["Targets"],
            as_reported(&row.targets),
            "case {case:?}: the stored targets must be the ones sent, got {:?}",
            crawler["Targets"]
        );
        assert_eq!(
            crawler["State"],
            json!(CRAWLER_STATE_READY),
            "case {case:?}: a created crawler is READY, got {:?}",
            crawler["State"]
        );
        assert_eq!(
            crawler["Role"],
            json!(ROLE_NAME),
            "case {case:?}: expected the crawler to carry the role IAM holds, got {:?}",
            crawler["Role"]
        );
    }
}

/// The run surface of such a crawler walks: the start puts it in `RUNNING`, a second start while
/// that crawl is in flight is refused, and the finish the clock owes brings it back to `READY`
/// with the crawl it ran reported — a crawl that FAILED, naming the target the object store does
/// not serve, read back the same way by the crawler, its history and its metrics.
#[tokio::test]
async fn the_run_surface_of_such_a_crawler_starts_and_comes_back_to_ready() {
    let (router, engine, role) = emulator_with_a_role().await;

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let name = format!("family-run-{index}");
        ok(
            &router,
            "CreateCrawler",
            &crawler_body(&name, &role_value(&role, row.by_arn), &row.targets),
        )
        .await;

        let started = ok(&router, "StartCrawler", &json!({ "Name": name })).await;
        assert_eq!(
            started,
            json!({}),
            "case {case:?}: StartCrawler reports no member of its own, got {started}"
        );
        // The transient window is held open through the store, so it is observable without
        // waiting for the span the clock owes.
        set_due_instant(&engine, far_future());

        let running = reported_crawler(&router, &name).await;
        assert_eq!(
            running["State"],
            json!(CRAWLER_STATE_RUNNING),
            "case {case:?}: the crawl is in flight, got {:?}",
            running["State"]
        );

        // "If the crawler is already running, returns a CrawlerRunningException."
        let (status, body) = call(&router, "StartCrawler", &json!({ "Name": name })).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a second start must be refused, got {status} with {body}"
        );
        assert!(
            error_code(&body).ends_with("CrawlerRunningException"),
            "case {case:?}: expected CrawlerRunningException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("Crawler with name {name} has already started"),
            "case {case:?}: expected the refusal to name the crawler, got {:?}",
            error_message(&body)
        );

        // The finish the clock owed is materialised by the next read.
        set_due_instant(&engine, already_past());
        let finished = reported_crawler(&router, &name).await;
        assert_eq!(
            finished["State"],
            json!(CRAWLER_STATE_READY),
            "case {case:?}: the owed finish brings the crawler back to READY, got {:?}",
            finished["State"]
        );
        assert_eq!(
            finished.pointer("/LastCrawl/Status"),
            Some(&json!(LAST_CRAWL_STATUS_FAILED)),
            "case {case:?}: a crawl of a target nothing serves is the crawl that failed, got \
             {finished}"
        );
        assert_eq!(
            finished.pointer("/LastCrawl/ErrorMessage"),
            Some(&json!(crawl_target_unreadable(&row.unreadable))),
            "case {case:?}: expected the crawl to name the target it could not read, got \
             {finished}"
        );

        // One record, read three ways: the crawler's last crawl, the crawler's history, and the
        // metrics of that crawler.
        let crawls = listed_crawls(&router, &name).await;
        assert_eq!(
            crawls.len(),
            1,
            "case {case:?}: the crawler has run exactly one crawl, got {crawls:?}"
        );
        assert_eq!(
            crawls[0].get("State"),
            Some(&json!(CRAWLER_HISTORY_STATE_FAILED)),
            "case {case:?}: the crawl is reported in the state it stands in, got {:?}",
            crawls[0]
        );
        assert_eq!(
            crawls[0].get("ErrorMessage"),
            Some(&json!(crawl_target_unreadable(&row.unreadable))),
            "case {case:?}: the history carries the reason the crawl failed, got {:?}",
            crawls[0]
        );

        let metrics = ok(
            &router,
            "GetCrawlerMetrics",
            &json!({ "CrawlerNameList": [name] }),
        )
        .await;
        assert_eq!(
            metrics["CrawlerMetricsList"]
                .as_array()
                .map(|list| list.len()),
            Some(1),
            "case {case:?}: the metrics of the crawler asked about are reported, got {metrics}"
        );
        assert_eq!(
            metrics.pointer("/CrawlerMetricsList/0/CrawlerName"),
            Some(&json!(name)),
            "case {case:?}: the reported metric names the crawler, got {metrics}"
        );
        assert_eq!(
            metrics.pointer("/CrawlerMetricsList/0/TablesCreated"),
            Some(&json!(0)),
            "case {case:?}: a crawl that read no data created no table, got {metrics}"
        );
    }
}

/// The refusals the family states for itself are still refusals: a crawler read under a name no
/// crawler in this account has is the read's own miss, and a create naming no crawl target at
/// all is refused and stores nothing — whichever way the request names none.
#[tokio::test]
async fn the_familys_own_refusals_are_answered_over_such_a_crawler() {
    let (router, _engine, role) = emulator_with_a_role().await;
    let unheld = format!("s3://{UNHELD_BUCKET}/data/");
    ok(
        &router,
        "CreateCrawler",
        &crawler_body("family-present", &role, &s3_targets(&[&unheld])),
    )
    .await;

    // The rows differ along the spelling of the absent name: one nothing created, and the stored
    // crawler's name in another casing — a crawler is addressed by name exactly as it was
    // created.
    for (case, name) in [
        ("a name nothing created", "family-absent"),
        ("the stored name in another casing", "FAMILY-PRESENT"),
    ] {
        let (status, body) = call(&router, "GetCrawler", &json!({ "Name": name })).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the read to be refused, got {status} with {body}"
        );
        assert!(
            error_code(&body).ends_with("EntityNotFoundException"),
            "case {case:?}: expected EntityNotFoundException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("Crawler entry with name {name} does not exist"),
            "case {case:?}: expected the miss to name the crawler, got {:?}",
            error_message(&body)
        );
    }

    // "At least one crawl target must be specified": the rows differ along how the request names
    // none of them.
    let rows: Vec<(&str, Value)> = vec![
        ("a Targets naming no list at all", json!({})),
        ("a Targets whose S3 list is empty", json!({ "S3Targets": [] })),
        (
            "a Targets whose every list is empty",
            json!({ "S3Targets": [], "JdbcTargets": [], "DynamoDBTargets": [] }),
        ),
    ];
    for (index, (case, targets)) in rows.into_iter().enumerate() {
        let name = format!("family-no-targets-{index}");
        let (status, body) = call(
            &router,
            "CreateCrawler",
            &crawler_body(&name, &role, &targets),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the create to be refused, got {status} with {body}"
        );
        assert!(
            error_code(&body).ends_with("InvalidInputException"),
            "case {case:?}: expected InvalidInputException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            "Targets are not defined",
            "case {case:?}: expected the refusal to state the targets, got {:?}",
            error_message(&body)
        );

        let (status, body) = call(&router, "GetCrawler", &json!({ "Name": name })).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a refused create must store no crawler, got {status} with {body}"
        );
        assert!(
            error_code(&body).ends_with("EntityNotFoundException"),
            "case {case:?}: expected the crawler to be absent, got {body}"
        );
    }

    // The refusals changed nothing: the crawler the suite created is still readable, still READY.
    let present = reported_crawler(&router, "family-present").await;
    assert_eq!(
        present["State"],
        json!(CRAWLER_STATE_READY),
        "the stored crawler must be untouched by the refusals, got {present}"
    );
}
