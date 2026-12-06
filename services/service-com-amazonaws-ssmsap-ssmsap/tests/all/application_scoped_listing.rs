// SPDX-License-Identifier: CC0-1.0

//! The scoping an optional `ApplicationId` gives a listing of this service, pinned on
//! EVERY listing that takes one: `ListComponents` and `ListDatabases`.
//!
//! The rule under test: an `ApplicationId` the request names narrows the listing to that
//! one application, which has to be registered in the Region the request was signed for —
//! an id naming none of them being refused with the 404 `ResourceNotFoundException` those
//! operations model, worded as this service words that condition — and a request naming no
//! application reaches every application registered in that Region, nothing more and
//! nothing less.
//!
//! Both operations resolve that scope through the one place this crate holds the rule
//! ([`service_com_amazonaws_ssmsap_ssmsap::state::RegionState::listed_applications`]), so
//! this suite drives the shared path through BOTH of them: the rows span the listing, how
//! many applications the Region holds, how many items each of them contributes, whether
//! the request names an application at all, the form of an id that resolves to nothing,
//! and how it came to resolve to nothing (never registered, registered in another Region,
//! deregistered).
//!
//! Every call goes through `MultiServiceRouter::dispatch` (the harness
//! `tests/all/application_lifecycle.rs` owns), so the restJson1 routing, the boundary
//! constraint walk, the handler and the response serialization all run exactly as they do
//! in the emulator binary. Nothing reaches into the store directly: an application is only
//! believed when a listing reports its resources back out of what a `RegisterApplication`
//! persisted.
//!
//! Nothing here waits a fixed time: a change the clock owes an application is materialised
//! by the first request at or after its due instant, so every wait LOOKS AGAIN for the
//! condition until it holds or a generous deadline passes.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use service_com_amazonaws_ssmsap_ssmsap::state::DECLARABLE_COMPONENT_TYPE_VALUES;

use crate::application_lifecycle::{valid_registration, Emulator, Reply, REGION};
use crate::validation_message_rendering::message;

/// A second regional endpoint, so a listing can be asked about an application registered
/// somewhere else.
const OTHER_REGION: &str = "eu-west-1";

/// The modelled error code and status both listings declare for an application that is not
/// registered (`smithy_query(query="operation", operation="ListComponents,ListDatabases")`:
/// `ResourceNotFoundException`, `@httpError 404`).
const RESOURCE_NOT_FOUND_EXCEPTION: &str = "ResourceNotFoundException";

/// The `ApplicationStatus` a settled registration reports
/// (`smithy_query(query="shape", shape="ApplicationStatus")`), which is when the discovery
/// a registration runs has produced the application's components.
const ACTIVATED: &str = "ACTIVATED";

/// How long a poll for a change the clock owes an application may go on before the case
/// fails. Generous by design: the loop waits for the CONDITION, so a slow host costs it
/// another turn rather than the case, and only a store that never settles runs it out.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll loop pauses before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(50);

/// What this service reports for an application that is not registered in the account and
/// Region the call reached: the `ApplicationId` the REQUEST carried inside a fixed
/// template, as the `ssm-sap` recordings of that condition show it.
fn not_found_message(reference: &str) -> String {
    format!("Application {reference} doesn't exist.")
}

/// One listing whose `ApplicationId` is OPTIONAL: how an assertion names it, the path it
/// is served at, and the output member its items come back in.
struct Listing {
    label: &'static str,
    path: &'static str,
    member: &'static str,
}

/// The rows: every operation of this service that takes an optional `ApplicationId` and
/// lists the resources of the applications it selects.
const LISTINGS: &[Listing] = &[
    Listing {
        label: "ListComponents",
        path: "/list-components",
        member: "Components",
    },
    Listing {
        label: "ListDatabases",
        path: "/list-databases",
        member: "Databases",
    },
];

/// One registration the suite makes, and what makes it differ from the others: how many
/// SAP HANA databases its credentials name and how many components it declares, so the
/// applications a listing reaches contribute different numbers of items.
struct Registration {
    id: &'static str,
    /// The `DatabaseName` of each `ApplicationCredential` the registration carries.
    database_names: &'static [&'static str],
    /// How many components the registration declares, beyond the SAP HANA component of
    /// its own SAP system.
    declared_components: usize,
}

/// The applications registered in the signed Region: three of them, of one, three and two
/// databases and of zero, one and two declared components.
const REGISTERED: &[Registration] = &[
    Registration {
        id: "scoped-alpha",
        database_names: &["HDB"],
        declared_components: 0,
    },
    Registration {
        id: "scoped-bravo",
        database_names: &["SYSTEMDB", "TNT1", "TNT2"],
        declared_components: 1,
    },
    Registration {
        id: "scoped-charlie",
        database_names: &["HDB", "TNT9"],
        declared_components: 2,
    },
];

/// A `RegisterApplication` body for `registration`: the smallest body a HANA application
/// is accepted with, with one `ApplicationCredential` per database name it asks for and
/// one `ComponentsInfo` entry per component it declares.
///
/// Each declaration carries a `ComponentType` the declaring member accepts
/// (`service_com_amazonaws_ssmsap_ssmsap::state::DECLARABLE_COMPONENT_TYPE_VALUES`), its
/// own `Sid` inside the modelled `^[A-Z][A-Z0-9]{2}$` and its own `Ec2InstanceId` inside
/// the modelled `^i-[\w\d]{17}$`.
fn registration_body(registration: &Registration) -> Value {
    let mut body = valid_registration(registration.id, "HANA");
    let object = body.as_object_mut().expect("the body is a JSON object");
    object.insert(
        "Credentials".to_string(),
        Value::Array(
            registration
                .database_names
                .iter()
                .map(|name| {
                    json!({
                        "DatabaseName": name,
                        "CredentialType": "ADMIN",
                        "SecretId": format!("sap/{name}/admin"),
                    })
                })
                .collect(),
        ),
    );
    if registration.declared_components > 0 {
        object.insert(
            "ComponentsInfo".to_string(),
            Value::Array(
                (0..registration.declared_components)
                    .map(|index| {
                        let component_type = DECLARABLE_COMPONENT_TYPE_VALUES
                            [index % DECLARABLE_COMPONENT_TYPE_VALUES.len()];
                        json!({
                            "ComponentType": component_type,
                            "Sid": format!("C{index:02}"),
                            "Ec2InstanceId": format!("i-{index:017}"),
                        })
                    })
                    .collect(),
            ),
        );
    }
    body
}

/// Register `id` in `region` and look again until the registration has settled, so the
/// discovery it runs has produced the application's components by the time a listing is
/// made.
async fn register_settled(emulator: &Emulator, region: &str, registration: &Registration) {
    let reply = emulator
        .send_in_region(
            region,
            "/register-application",
            registration_body(registration),
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "case {:?}: expected 200 from RegisterApplication, got {reply:?}",
        registration.id
    );
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let read = emulator
            .send_in_region(
                region,
                "/get-application",
                json!({"ApplicationId": registration.id}),
            )
            .await;
        if read.status == 200 && read.app_str("Status") == ACTIVATED {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: expected Status {ACTIVATED} in {region}, got {read:?}",
            registration.id
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// Deregister `id` and look again until it resolves for nobody, which is when the removal
/// the clock owes the deregistration has fallen due.
async fn deregister_settled(emulator: &Emulator, id: &str) {
    let reply = emulator
        .send("/deregister-application", json!({"ApplicationId": id}))
        .await;
    assert_eq!(
        reply.status, 200,
        "case {id:?}: expected 200 from DeregisterApplication, got {reply:?}"
    );
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let read = emulator
            .send("/get-application", json!({"ApplicationId": id}))
            .await;
        if read.status != 200 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {id:?}: expected the deregistration to remove it, got {read:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// Ask `listing` at `region`, with the body `application_id` implies: a named application,
/// or no `ApplicationId` member at all.
async fn list(
    emulator: &Emulator,
    region: &str,
    listing: &Listing,
    application_id: Option<&str>,
) -> Reply {
    let mut body = Map::new();
    if let Some(application_id) = application_id {
        body.insert("ApplicationId".to_string(), json!(application_id));
    }
    emulator
        .send_in_region(region, listing.path, Value::Object(body))
        .await
}

/// The items a listing reported, in the order it reported them.
fn items(reply: &Reply, listing: &Listing) -> Vec<Value> {
    reply
        .member(listing.member)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The `ApplicationId` every reported item belongs to.
fn application_ids(items: &[Value]) -> BTreeSet<String> {
    items
        .iter()
        .map(|item| {
            item.get("ApplicationId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// RULE: a listing that names an application reports exactly that application's items, and
/// one that names none reports exactly the items of every application registered in the
/// Region it was signed for — so the unnarrowed listing is the narrowed ones joined, for
/// every listing that takes an optional `ApplicationId`.
#[tokio::test]
async fn an_optional_application_id_selects_the_applications_a_listing_reports() {
    let emulator = Emulator::new();
    for registration in REGISTERED {
        register_settled(&emulator, REGION, registration).await;
    }
    // An application of ANOTHER Region: no listing here reaches it, whether or not the
    // request names it.
    register_settled(
        &emulator,
        OTHER_REGION,
        &Registration {
            id: "scoped-elsewhere",
            database_names: &["HDB"],
            declared_components: 1,
        },
    )
    .await;

    for listing in LISTINGS {
        let label = listing.label;
        let every = list(&emulator, REGION, listing, None).await;
        assert_eq!(
            every.status, 200,
            "case {label:?}/no ApplicationId: expected 200, got {every:?}"
        );
        let reported = items(&every, listing);
        let registered_ids: BTreeSet<String> =
            REGISTERED.iter().map(|row| row.id.to_string()).collect();
        assert_eq!(
            application_ids(&reported),
            registered_ids,
            "case {label:?}/no ApplicationId: expected the applications of the signed \
             Region, got {:?}",
            application_ids(&reported)
        );

        // Each registered id, one at a time: the listing reports that application's items
        // and no other's, and reports them exactly as the unnarrowed listing did.
        let mut joined: Vec<Value> = Vec::new();
        for registration in REGISTERED {
            let id = registration.id;
            let narrowed = list(&emulator, REGION, listing, Some(id)).await;
            assert_eq!(
                narrowed.status, 200,
                "case {label:?}/{id:?}: expected 200, got {narrowed:?}"
            );
            let narrowed = items(&narrowed, listing);
            assert!(
                !narrowed.is_empty(),
                "case {label:?}/{id:?}: expected the application's own items, got \
                 {narrowed:?}"
            );
            assert_eq!(
                application_ids(&narrowed),
                BTreeSet::from([id.to_string()]),
                "case {label:?}/{id:?}: expected only that application's items, got {:?}",
                application_ids(&narrowed)
            );
            let expected: Vec<Value> = reported
                .iter()
                .filter(|item| {
                    item.get("ApplicationId").and_then(Value::as_str) == Some(id)
                })
                .cloned()
                .collect();
            assert_eq!(
                narrowed, expected,
                "case {label:?}/{id:?}: expected the unnarrowed listing's own items for \
                 it, got {narrowed:?}"
            );
            joined.extend(narrowed);
        }
        // The candidate set an absent `ApplicationId` falls back to IS every application
        // of the Region: the narrowed listings joined are the unnarrowed listing.
        joined.sort_by_key(ToString::to_string);
        let mut all = reported.clone();
        all.sort_by_key(ToString::to_string);
        assert_eq!(
            joined, all,
            "case {label:?}/joined: expected the unnarrowed listing to be its narrowings \
             joined, got {joined:?}"
        );

        // Naming an application of another Region reaches nothing here, and the listing
        // taken THERE reports that application alone.
        let elsewhere = list(&emulator, REGION, listing, Some("scoped-elsewhere")).await;
        assert_eq!(
            elsewhere.status, 404,
            "case {label:?}/another Region's application: expected 404, got {elsewhere:?}"
        );
        let there = list(&emulator, OTHER_REGION, listing, None).await;
        assert_eq!(
            application_ids(&items(&there, listing)),
            BTreeSet::from(["scoped-elsewhere".to_string()]),
            "case {label:?}/{OTHER_REGION}: expected only the application registered \
             there, got {there:?}"
        );
    }
}

/// RULE: an `ApplicationId` no application of the signed Region answers is refused with
/// the 404 `ResourceNotFoundException` those listings model, worded as this service words
/// that condition — whatever the form of the id, however it came to answer nothing, and
/// whichever of the listings is asked.
#[tokio::test]
async fn an_application_id_that_resolves_to_nothing_is_refused_by_every_listing() {
    let emulator = Emulator::new();
    register_settled(&emulator, REGION, &REGISTERED[0]).await;
    register_settled(
        &emulator,
        OTHER_REGION,
        &Registration {
            id: "scoped-other-region",
            database_names: &["HDB"],
            declared_components: 0,
        },
    )
    .await;
    register_settled(
        &emulator,
        REGION,
        &Registration {
            id: "scoped-gone",
            database_names: &["HDB"],
            declared_components: 0,
        },
    )
    .await;
    deregister_settled(&emulator, "scoped-gone").await;

    // Every row satisfies the modelled `ApplicationId` constraints (length 1..60, pattern
    // `^[\w\d\.-]+$`), so the refusal under test is the handler's rather than the boundary
    // validator's: the forms span one character, the length bound, and the dot and dash
    // the pattern admits, and the conditions span an id nothing ever registered, one
    // registered in another Region, and one registered here and deregistered.
    let at_length_bound = "s".repeat(60);
    let references: Vec<(&str, String)> = vec![
        ("one character", "a".to_string()),
        ("never registered", "scoped-absent".to_string()),
        ("dots and dashes", "scoped.absent-9.0".to_string()),
        ("at the length bound", at_length_bound),
        ("registered in another Region", "scoped-other-region".to_string()),
        ("deregistered", "scoped-gone".to_string()),
    ];

    for listing in LISTINGS {
        let label = listing.label;
        // What the listing reports before any refusal: a refused call must leave it
        // exactly there.
        let before = items(&list(&emulator, REGION, listing, None).await, listing);
        for (case, reference) in &references {
            let reply = list(&emulator, REGION, listing, Some(reference)).await;
            assert_eq!(
                reply.status, 404,
                "case {label:?}/{case:?}: expected 404, got {reply:?}"
            );
            assert_eq!(
                reply.code(),
                RESOURCE_NOT_FOUND_EXCEPTION,
                "case {label:?}/{case:?}: expected {RESOURCE_NOT_FOUND_EXCEPTION}, got \
                 {reply:?}"
            );
            assert_eq!(
                message(&reply),
                not_found_message(reference),
                "case {label:?}/{case:?}: expected {:?}, got {:?}",
                not_found_message(reference),
                message(&reply)
            );
        }
        let after = items(&list(&emulator, REGION, listing, None).await, listing);
        assert_eq!(
            after, before,
            "case {label:?}/after the refusals: expected {before:?}, got {after:?}"
        );
    }
}
