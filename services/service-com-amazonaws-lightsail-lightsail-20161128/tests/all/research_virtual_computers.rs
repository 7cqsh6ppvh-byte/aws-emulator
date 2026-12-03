// SPDX-License-Identifier: CC0-1.0

//! The Lightsail for Research surface, driven end to end over the wire through
//! the same front door a client uses: `POST /` with `X-Amz-Target:
//! Lightsail_20161128.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router.
//!
//! The rule under test: `appCategory` SELECTS a published catalog, and the
//! catalog it selects is served all the way through — every blueprint
//! `GetBlueprints(appCategory=…)` reports and every bundle
//! `GetBundles(appCategory=…)` reports is one `CreateInstances` resolves, the
//! virtual computer it creates carries that category, and the GUI (Amazon DCV)
//! session operations — which apply to a Lightsail for Research resource and to
//! nothing else — are served for it. A catalog that lists what the create cannot
//! use, or a create that mints a computer the session operations then refuse,
//! breaks the surface in the same place.
//!
//! So the cases are TABLES over the catalogs themselves rather than over one
//! recorded pair: every reported Research blueprint crossed with every reported
//! Research plan, each driven through the create, the read-back and the session
//! operations. The catalogs are read from the API, so a row the catalog gains is
//! exercised without this suite being edited.
//!
//! The harness is the one `instance_lifecycle.rs` has, and the GUI-session
//! helpers are `gui_session_start.rs`'.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_lightsail_lightsail_20161128::state;

use crate::instance_lifecycle::{error_code, wait_for_state, Emulator};

/// The endpoint a case announces, so a session URL is built from an address this
/// emulator answers on.
const HOST: &str = "lightsail.localhost.emulator:9297";

/// The one value of the modelled `AppCategory` enum
/// (`smithy_query(query="shape",shape="AppCategory")`), which both catalog reads
/// take and which a Research blueprint reports.
const APP_CATEGORY: &str = "LfR";

/// The Region every case here works in.
const REGION: &str = "us-east-1";

/// An Availability Zone of [`REGION`] — a create needs one the Region publishes.
const ZONE: &str = "us-east-1a";

/// How long a case waits for a transition the clock owes before giving up. A
/// generous ceiling: the cases poll for the CONDITION, so a slow host only takes
/// longer to pass.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(30);

/// The modelled `Status` a GUI session reports once it is up
/// (`smithy_query(query="shape",shape="Status")`).
const SESSION_STARTED: &str = "started";

/// One page-walked catalog read.
async fn walk(emulator: &Emulator, operation: &str, member: &str, body: Value) -> Vec<Value> {
    let mut reported = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut request = body.clone();
        if let Some(token) = &token {
            request["pageToken"] = json!(token);
        }
        let answered = emulator
            .ok_at(Some(HOST), Some(REGION), operation, request)
            .await;
        let page = answered[member].as_array().unwrap_or_else(|| {
            panic!("case {operation}: expected a {member} array, got {answered:?}")
        });
        reported.extend(page.iter().cloned());
        match answered["nextPageToken"].as_str() {
            Some(next) => token = Some(next.to_string()),
            None => return reported,
        }
        assert!(
            reported.len() < 1_000,
            "case {operation}: the page walk did not terminate, got {} entries",
            reported.len()
        );
    }
}

/// The blueprints `GetBlueprints` reports for `app_category`.
async fn blueprints(emulator: &Emulator, app_category: Option<&str>) -> Vec<Value> {
    let body = match app_category {
        Some(category) => json!({"appCategory": category}),
        None => json!({}),
    };
    walk(emulator, "GetBlueprints", "blueprints", body).await
}

/// The bundles `GetBundles` reports for `app_category`.
async fn bundles(emulator: &Emulator, app_category: Option<&str>) -> Vec<Value> {
    let body = match app_category {
        Some(category) => json!({"appCategory": category}),
        None => json!({}),
    };
    walk(emulator, "GetBundles", "bundles", body).await
}

/// The string member `member` of `entry`.
fn text(case: &str, entry: &Value, member: &str) -> String {
    entry[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: expected a {member} on {entry:?}"))
        .to_string()
}

/// The ids of `entries`, in the order the catalog reported them.
fn ids(case: &str, entries: &[Value], member: &str) -> Vec<String> {
    entries
        .iter()
        .map(|entry| text(case, entry, member))
        .collect()
}

/// Create one virtual computer from `blueprint_id` on `bundle_id`, requiring
/// success.
async fn create(emulator: &Emulator, name: &str, blueprint_id: &str, bundle_id: &str) {
    emulator
        .ok_at(
            Some(HOST),
            Some(REGION),
            "CreateInstances",
            json!({
                "instanceNames": [name],
                "availabilityZone": ZONE,
                "blueprintId": blueprint_id,
                "bundleId": bundle_id,
            }),
        )
        .await;
}

/// The stored instance `name`, as `GetInstance` reports it.
async fn instance(emulator: &Emulator, name: &str) -> Value {
    emulator
        .ok_at(
            Some(HOST),
            Some(REGION),
            "GetInstance",
            json!({"instanceName": name}),
        )
        .await["instance"]
        .clone()
}

/// The `CreateGUISessionAccessDetails` answer for `name`.
async fn access_details(emulator: &Emulator, name: &str) -> Value {
    emulator
        .ok_at(
            Some(HOST),
            Some(REGION),
            "CreateGUISessionAccessDetails",
            json!({"resourceName": name}),
        )
        .await
}

/// Poll the access details of `name` until the session reports `started`.
///
/// A session comes up a transition span after the start, so the case waits for
/// the CONDITION rather than for a time: it looks again until the status holds or
/// a generous deadline passes.
async fn wait_for_started_session(emulator: &Emulator, name: &str) -> Value {
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let reported = access_details(emulator, name).await;
        if reported["status"].as_str() == Some(SESSION_STARTED) {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case waiting for a started session on {name}: got {reported:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

// ---------------------------------------------------------------------------
// The published catalogs
// ---------------------------------------------------------------------------

/// RULE: the category selects a catalog that is SERVED: it reports at least one
/// blueprint and at least one plan, every reported row carries the category (a
/// blueprint in `appCategory`, a plan in `supportedAppCategories`), and no row of
/// it is a row of the catalog a request naming no category reports.
#[tokio::test]
async fn the_research_catalogs_are_published_and_disjoint_from_the_instance_catalogs() {
    let emulator = Emulator::new();

    let research_blueprints = blueprints(&emulator, Some(APP_CATEGORY)).await;
    let research_bundles = bundles(&emulator, Some(APP_CATEGORY)).await;
    assert!(
        !research_blueprints.is_empty(),
        "case appCategory {APP_CATEGORY}: expected at least one published Research blueprint"
    );
    assert!(
        !research_bundles.is_empty(),
        "case appCategory {APP_CATEGORY}: expected at least one published Research plan"
    );

    for blueprint in &research_blueprints {
        let case = format!("the Research blueprint {blueprint:?}");
        assert_eq!(
            blueprint["appCategory"].as_str(),
            Some(APP_CATEGORY),
            "case {case}: a Research blueprint reports the category of its catalog"
        );
        assert_eq!(
            blueprint["isActive"].as_bool(),
            Some(true),
            "case {case}: a published Research blueprint is active, so it can be created from"
        );
        let blueprint_type = text(&case, blueprint, "type");
        assert!(
            ["os", "app"].contains(&blueprint_type.as_str()),
            "case {case}: expected a modelled BlueprintType, got {blueprint_type:?}"
        );
    }
    for bundle in &research_bundles {
        let case = format!("the Research plan {bundle:?}");
        assert_eq!(
            bundle["supportedAppCategories"],
            json!([APP_CATEGORY]),
            "case {case}: a Research plan publishes the category it supports"
        );
        assert_eq!(
            bundle["isActive"].as_bool(),
            Some(true),
            "case {case}: a published Research plan is active, so it can be created on"
        );
        for member in ["cpuCount", "ramSizeInGb", "diskSizeInGb", "power", "price"] {
            assert!(
                bundle[member].as_f64().is_some_and(|value| value > 0.0),
                "case {case}: expected a published {member}, got {:?}",
                bundle[member]
            );
        }
    }

    // The category SELECTS a catalog rather than filtering the other one, so the
    // two are disjoint in both directions.
    let instance_blueprints = ids(
        "the instance blueprints",
        &blueprints(&emulator, None).await,
        "blueprintId",
    );
    let instance_bundles = ids(
        "the instance plans",
        &bundles(&emulator, None).await,
        "bundleId",
    );
    for id in ids(
        "the Research blueprints",
        &research_blueprints,
        "blueprintId",
    ) {
        assert!(
            !instance_blueprints.contains(&id),
            "case the Research blueprint {id:?}: it must not be reported as an instance \
             blueprint, got {instance_blueprints:?}"
        );
    }
    for id in ids("the Research plans", &research_bundles, "bundleId") {
        assert!(
            !instance_bundles.contains(&id),
            "case the Research plan {id:?}: it must not be reported as an instance plan, got \
             {instance_bundles:?}"
        );
    }

    // Reading a catalog changes nothing: the same read answers the same rows.
    assert_eq!(
        ids(
            "the second Research blueprint read",
            &blueprints(&emulator, Some(APP_CATEGORY)).await,
            "blueprintId"
        ),
        ids(
            "the first Research blueprint read",
            &research_blueprints,
            "blueprintId"
        ),
        "case reading the Research blueprints twice: expected the same catalog"
    );
}

/// RULE: every pair the catalogs report can be created from — the id a catalog
/// publishes is an id the create resolves — and the computer reads back carrying
/// that blueprint and that plan's own hardware.
#[tokio::test]
async fn every_published_research_pair_creates_a_virtual_computer() {
    let emulator = Emulator::new();
    let research_blueprints = blueprints(&emulator, Some(APP_CATEGORY)).await;
    let research_bundles = bundles(&emulator, Some(APP_CATEGORY)).await;

    for (blueprint_index, blueprint) in research_blueprints.iter().enumerate() {
        for (bundle_index, bundle) in research_bundles.iter().enumerate() {
            let blueprint_id = text("a Research blueprint", blueprint, "blueprintId");
            let bundle_id = text("a Research plan", bundle, "bundleId");
            let case = format!("{blueprint_id} on {bundle_id}");
            let name = format!("research-{blueprint_index}-{bundle_index}");

            create(&emulator, &name, &blueprint_id, &bundle_id).await;
            wait_for_state(&emulator, &name, "running").await;

            let read = instance(&emulator, &name).await;
            assert_eq!(
                read["blueprintId"].as_str(),
                Some(blueprint_id.as_str()),
                "case {case}: expected the created blueprint back, got {read:?}"
            );
            assert_eq!(
                read["bundleId"].as_str(),
                Some(bundle_id.as_str()),
                "case {case}: expected the created plan back, got {read:?}"
            );
            assert_eq!(
                read["blueprintName"].as_str(),
                blueprint["name"].as_str(),
                "case {case}: expected the catalog's own name for the image, got {read:?}"
            );
            // The hardware is the PLAN's, so the computer reports the figures the
            // catalog published for it.
            for (instance_member, bundle_member) in
                [("cpuCount", "cpuCount"), ("ramSizeInGb", "ramSizeInGb")]
            {
                assert_eq!(
                    read["hardware"][instance_member], bundle[bundle_member],
                    "case {case}: expected the plan's own {bundle_member}, got {read:?}"
                );
            }
        }
    }
}

/// RULE: an image runs on a plan that SUPPORTS it — a plan publishes the
/// categories it supports in `supportedAppCategories`, so a Research image needs
/// a plan carrying its category and an instance blueprint one carrying none — and
/// a pair the catalogs do not offer together creates nothing.
///
/// The rows are the two ways to cross the two published catalogs, each driven with
/// every Research blueprint and plan the API reports, and the controls are the
/// pairs from one catalog, which are served.
#[tokio::test]
async fn an_image_and_a_plan_from_different_catalogs_create_nothing() {
    let emulator = Emulator::new();
    let research_blueprint = text(
        "the Research blueprint",
        blueprints(&emulator, Some(APP_CATEGORY))
            .await
            .first()
            .expect("the Research catalog publishes a blueprint"),
        "blueprintId",
    );
    let research_bundle = text(
        "the Research plan",
        bundles(&emulator, Some(APP_CATEGORY))
            .await
            .first()
            .expect("the Research catalog publishes a plan"),
        "bundleId",
    );
    // An instance blueprint and an instance plan, from the catalogs a request
    // naming no category reports.
    let instance_blueprint = "amazon_linux_2023";
    let instance_bundle = "nano_3_0";

    let mismatched: &[(&str, &str, &str)] = &[
        (
            "a Research image on an instance plan",
            research_blueprint.as_str(),
            instance_bundle,
        ),
        (
            "an instance blueprint on a Research plan",
            instance_blueprint,
            research_bundle.as_str(),
        ),
    ];

    for (index, (case, blueprint_id, bundle_id)) in mismatched.iter().enumerate() {
        let name = format!("mismatched-{index}");
        let (status, refused) = emulator
            .call_at(
                Some(HOST),
                Some(REGION),
                "CreateInstances",
                json!({
                    "instanceNames": [name],
                    "availabilityZone": ZONE,
                    "blueprintId": blueprint_id,
                    "bundleId": bundle_id,
                }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case}: expected HTTP 400, got {status} {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            "InvalidInputException",
            "case {case}: expected the modelled InvalidInputException, got {refused:?}"
        );
        let message = refused["message"].as_str().unwrap_or("<no message>");
        assert!(
            message.contains(bundle_id),
            "case {case}: the refusal names the plan the request carried, got {message:?}"
        );
        // Nothing was created: the name is still unknown.
        let (missing_status, missing) = emulator
            .call_at(
                Some(HOST),
                Some(REGION),
                "GetInstance",
                json!({"instanceName": name}),
            )
            .await;
        assert_eq!(
            missing_status, 400,
            "case {case}: a refused create stores nothing, got {missing_status} {missing:?}"
        );
    }

    // The controls: a pair from ONE catalog is served, either catalog.
    for (index, (case, blueprint_id, bundle_id)) in [
        (
            "a Research pair",
            research_blueprint.as_str(),
            research_bundle.as_str(),
        ),
        ("an instance pair", instance_blueprint, instance_bundle),
    ]
    .iter()
    .enumerate()
    {
        let name = format!("matched-{index}");
        create(&emulator, &name, blueprint_id, bundle_id).await;
        wait_for_state(&emulator, &name, "running").await;
        let read = instance(&emulator, &name).await;
        assert_eq!(
            (read["blueprintId"].as_str(), read["bundleId"].as_str()),
            (Some(*blueprint_id), Some(*bundle_id)),
            "case {case}: expected the created pair back, got {read:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The sessions the catalog makes reachable
// ---------------------------------------------------------------------------

/// RULE: a computer created from a Research blueprint IS a Lightsail for Research
/// resource, so every GUI-session operation is served for it: the access details
/// create the pair of session URLs — empty until a session is opened on them —
/// the start logs an
/// operation that has failed in no way and makes those URLs addresses, and the
/// stop is accepted and leaves the pair without addresses again.
#[tokio::test]
async fn a_computer_created_from_the_research_catalog_serves_its_gui_session() {
    let emulator = Emulator::new();
    let research_blueprints = blueprints(&emulator, Some(APP_CATEGORY)).await;
    let bundle_id = text(
        "the Research plan",
        bundles(&emulator, Some(APP_CATEGORY))
            .await
            .first()
            .expect("the Research catalog publishes a plan"),
        "bundleId",
    );

    for (index, blueprint) in research_blueprints.iter().enumerate() {
        let blueprint_id = text("a Research blueprint", blueprint, "blueprintId");
        let case = format!("{blueprint_id} on {bundle_id}");
        let name = format!("research-session-{index}");
        create(&emulator, &name, &blueprint_id, &bundle_id).await;
        wait_for_state(&emulator, &name, "running").await;

        // Before anything opens a session, the access details are what CREATE
        // the pair of URLs: both are reported, the session they address is
        // `notStarted`, each URL is empty — following one would reach nothing —
        // and nothing has failed.
        let created = access_details(&emulator, &name).await;
        assert_eq!(
            created["status"].as_str(),
            Some("notStarted"),
            "case {case}: nobody has opened a session on the created access, got {created:?}"
        );
        assert_eq!(
            created["failureReason"].as_str(),
            Some(""),
            "case {case}: nothing failed, so the reason is reported empty, got {created:?}"
        );
        let urls: Vec<&str> = created["sessions"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case}: expected a sessions list, got {created:?}"))
            .iter()
            .map(|session| session["url"].as_str().unwrap_or("<no url>"))
            .collect();
        assert_eq!(
            urls,
            vec!["", ""],
            "case {case}: a session nobody has opened announces no address, got {created:?}"
        );

        // The start is SERVED, and logs one entry against the computer.
        let started = emulator
            .ok_at(
                Some(HOST),
                Some(REGION),
                "StartGUISession",
                json!({"resourceName": name}),
            )
            .await;
        let logged = started["operations"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case}: expected an operations list, got {started:?}"));
        assert_eq!(
            logged.len(),
            1,
            "case {case}: the call acts on one computer, so it logs one entry, got {logged:?}"
        );
        let entry = &logged[0];
        assert_eq!(
            (
                entry["operationType"].as_str(),
                entry["resourceName"].as_str(),
                entry["resourceType"].as_str(),
            ),
            (Some("StartGUISession"), Some(name.as_str()), Some("Instance")),
            "case {case}: expected the entry to record the start on the computer, got {entry:?}"
        );
        // Nothing has failed, and the entry says so rather than leaving a caller
        // that polls it a null to branch on.
        assert_eq!(
            entry["errorCode"].as_str(),
            Some(""),
            "case {case}: an accepted start has failed in no way, got {entry:?}"
        );
        assert_eq!(
            entry["errorDetails"].as_str(),
            Some(""),
            "case {case}: an accepted start has failed in no way, got {entry:?}"
        );

        // Once the clock has brought the session up, the access details report
        // its pair of sessions, each addressed by a URL on the endpoint the
        // request arrived at.
        let reported = wait_for_started_session(&emulator, &name).await;
        let sessions = reported["sessions"].as_array().unwrap_or_else(|| {
            panic!("case {case}: expected a sessions list, got {reported:?}")
        });
        assert_eq!(
            sessions.len(),
            2,
            "case {case}: expected the application and operating-system sessions, got \
             {sessions:?}"
        );
        assert_eq!(
            sessions
                .iter()
                .filter(|session| session["isPrimary"].as_bool() == Some(true))
                .count(),
            1,
            "case {case}: exactly one session of the pair is the primary one, got {sessions:?}"
        );
        for session in sessions {
            let url = text(&case, session, "url");
            assert!(
                url.starts_with("https://")
                    && url.contains(HOST)
                    && url.contains(&name)
                    && url.contains("authToken="),
                "case {case}: expected an https URL on this endpoint, naming the computer and \
                 carrying the access token, got {url:?}"
            );
        }
        assert_eq!(
            reported["percentageComplete"].as_i64(),
            Some(100),
            "case {case}: a started session has finished coming up, got {reported:?}"
        );

        // And the stop is served too, on the same computer.
        let stopped = emulator
            .ok_at(
                Some(HOST),
                Some(REGION),
                "StopGUISession",
                json!({"resourceName": name}),
            )
            .await;
        assert_eq!(
            stopped["operations"]
                .as_array()
                .and_then(|entries| entries.first())
                .and_then(|entry| entry["operationType"].as_str()),
            Some("StopGUISession"),
            "case {case}: expected the stop to be logged against the computer, got {stopped:?}"
        );

        // The pair the create left in place is still reported for the closed
        // session, with no address: the session those URLs reached is gone, and
        // resuming it is `StartGUISession`'s business.
        let closed = access_details(&emulator, &name).await;
        let closed_status = closed["status"].as_str().unwrap_or("<no status>");
        assert!(
            closed_status == "stopping" || closed_status == "stopped",
            "case {case}: a terminated session is closing or closed, got {closed:?}"
        );
        let closed_urls: Vec<&str> = closed["sessions"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case}: expected a sessions list, got {closed:?}"))
            .iter()
            .map(|session| session["url"].as_str().unwrap_or("<no url>"))
            .collect();
        assert_eq!(
            closed_urls,
            vec!["", ""],
            "case {case}: a terminated session announces no address, got {closed:?}"
        );
    }
}

/// RULE: the gate is about the catalog the computer's blueprint came out of, so a
/// computer created from an INSTANCE blueprint is refused by the same operations
/// the Research computer is served by — in the same store, so the difference is
/// the blueprint and nothing else.
#[tokio::test]
async fn the_same_operations_refuse_a_computer_of_the_instance_catalog() {
    let emulator = Emulator::new();
    let blueprint_id = text(
        "the Research blueprint",
        blueprints(&emulator, Some(APP_CATEGORY))
            .await
            .first()
            .expect("the Research catalog publishes a blueprint"),
        "blueprintId",
    );
    let bundle_id = text(
        "the Research plan",
        bundles(&emulator, Some(APP_CATEGORY))
            .await
            .first()
            .expect("the Research catalog publishes a plan"),
        "bundleId",
    );

    create(&emulator, "research-computer", &blueprint_id, &bundle_id).await;
    create(&emulator, "instance-computer", "amazon_linux_2023", "nano_3_0").await;
    wait_for_state(&emulator, "research-computer", "running").await;
    wait_for_state(&emulator, "instance-computer", "running").await;

    for operation in [
        "StartGUISession",
        "CreateGUISessionAccessDetails",
        "StopGUISession",
    ] {
        emulator
            .ok_at(
                Some(HOST),
                Some(REGION),
                operation,
                json!({"resourceName": "research-computer"}),
            )
            .await;

        let (status, refused) = emulator
            .call_at(
                Some(HOST),
                Some(REGION),
                operation,
                json!({"resourceName": "instance-computer"}),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {operation} on the instance computer: expected HTTP 400, got {status} \
             {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            "InvalidInputException",
            "case {operation} on the instance computer: expected InvalidInputException, got \
             {refused:?}"
        );
        assert_eq!(
            refused["message"].as_str(),
            Some("instance-computer isn't a Lightsail for Research resource."),
            "case {operation} on the instance computer: expected the service's sentence, got \
             {refused:?}"
        );
    }

    // The stored category is the category of the catalog each computer's
    // blueprint came out of, which is what the gate reads.
    let categories = state::with_state(emulator.engine(), |store| {
        [
            store
                .instance("research-computer")
                .and_then(|computer| computer.app_category.clone()),
            store
                .instance("instance-computer")
                .and_then(|computer| computer.app_category.clone()),
        ]
    })
    .expect("the suite's engine is the shared in-memory one");
    assert_eq!(
        categories,
        [Some(APP_CATEGORY.to_string()), None],
        "case the stamped categories: expected the Research computer to carry the category and \
         the instance computer none"
    );
}
