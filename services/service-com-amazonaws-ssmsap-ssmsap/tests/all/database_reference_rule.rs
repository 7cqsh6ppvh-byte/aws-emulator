// SPDX-License-Identifier: CC0-1.0

//! Which members of a read NAME one SAP HANA database, driven over the wire.
//!
//! RULE under test: a database is a sub-resource of a registered application, so a request
//! names one either by that database's own ARN or by the WHOLE path of ids down to it —
//! `ApplicationId`, `ComponentId` and `DatabaseId` together — and a request carrying only
//! part of that path names no database at all and is refused with the modelled
//! `ValidationException` (HTTP 400) in the sentence the service states that rule in
//! (`service_com_amazonaws_ssmsap_ssmsap::state::MISSING_DATABASE_IDENTIFIER_MESSAGE`, read
//! from the service rather than spelled out here, so the rule the service STATES and the
//! requests it serves are pinned together).
//!
//! Every case goes through the real router (the harness
//! `tests/all/application_lifecycle.rs` owns), so the restJson1 routing, the boundary
//! constraint walk, the handler and the response serialization all run exactly as they do
//! in the emulator binary. Nothing reaches into `crate::state`.
//!
//! The table spans what the rule generalises over: EVERY subset of the three ids a request
//! can carry (enumerated, not listed by hand), the ARN alone and the ARN beside each of
//! those subsets, a database id two registrations of the Region both hold, and a database
//! named by the registration's own `DatabaseArn` rather than by a credential. It also
//! spans the condition next door: a COMPLETE reference whose ids resolve to nothing is
//! refused for what it names, never in the words of a request that names nothing.

use serde_json::{json, Map, Value};
use service_com_amazonaws_ssmsap_ssmsap::state::MISSING_DATABASE_IDENTIFIER_MESSAGE;

use crate::application_lifecycle::{
    hana_component_id, settle, valid_registration, Emulator, Reply,
};
use crate::list_databases::expected_arn;
use crate::validation_message_rendering::{message, VALIDATION_EXCEPTION};

/// One registration, and the database every row reads out of it.
struct Registered {
    application_id: &'static str,
    /// The `Sid` the registration carries, which is the System ID of its HANA component.
    sid: &'static str,
    /// The `DatabaseName` of each `ApplicationCredential` the registration declares.
    database_names: &'static [&'static str],
}

/// The registrations: two applications that BOTH hold a database called `SYSTEMDB`, so a
/// reference that names less than the whole path down to one of them names no single
/// database even in principle.
const REGISTRATIONS: &[Registered] = &[
    Registered {
        application_id: "reference-rule-first",
        sid: "RUL",
        database_names: &["SYSTEMDB", "TNT1"],
    },
    Registered {
        application_id: "reference-rule-second",
        sid: "SEC",
        database_names: &["SYSTEMDB"],
    },
];

/// The `RegisterApplication` body for `registered`, built on the shared builder so the
/// members a HANA registration conditionally requires are the ones that builder supplies.
fn registration(registered: &Registered) -> Value {
    let mut body: Map<String, Value> = valid_registration(registered.application_id, "HANA")
        .as_object()
        .cloned()
        .expect("a registration body is a JSON object");
    body.insert("Sid".into(), json!(registered.sid));
    body.insert(
        "Credentials".into(),
        Value::Array(
            registered
                .database_names
                .iter()
                .map(|database_name| {
                    json!({
                        "DatabaseName": database_name,
                        "CredentialType": "ADMIN",
                        "SecretId": format!("sap/{}/admin", database_name.to_ascii_lowercase()),
                    })
                })
                .collect(),
        ),
    );
    Value::Object(body)
}

/// Register every row and wait out the clock once, so each application is up.
async fn register_all(emulator: &Emulator) {
    for registered in REGISTRATIONS {
        let reply = emulator
            .send("/register-application", registration(registered))
            .await;
        assert_eq!(
            reply.status, 200,
            "case {:?}: expected 200 from RegisterApplication, got {reply:?}",
            registered.application_id
        );
    }
    settle().await;
}

/// `GetDatabase` with `body`.
async fn get_database(emulator: &Emulator, body: Value) -> Reply {
    emulator.send("/get-database", body).await
}

/// The three members of the id path, each with the value that names the first
/// registration's `SYSTEMDB` database.
fn path_members(registered: &Registered, database_id: &str) -> [(&'static str, Value); 3] {
    [
        ("ApplicationId", json!(registered.application_id)),
        ("ComponentId", json!(hana_component_id(registered.sid))),
        ("DatabaseId", json!(database_id)),
    ]
}

/// The request body carrying exactly the members of `members` whose bit is set in `mask`.
fn subset(members: &[(&str, Value)], mask: usize) -> Value {
    let mut body = Map::new();
    for (index, (name, value)) in members.iter().enumerate() {
        if mask & (1 << index) != 0 {
            body.insert((*name).to_string(), value.clone());
        }
    }
    Value::Object(body)
}

/// How a row of the enumeration names itself.
fn label(body: &Value) -> String {
    let named: Vec<String> = body
        .as_object()
        .map(|members| members.keys().cloned().collect())
        .unwrap_or_default();
    if named.is_empty() {
        "a request naming no member at all".to_string()
    } else {
        format!("a request naming {}", named.join(", "))
    }
}

/// Assert `reply` is the refusal of a request that names no database: the modelled
/// `ValidationException` (HTTP 400), in the service's own words for that condition, and
/// carrying no database.
fn assert_names_no_database(case: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected 400 from GetDatabase, got {reply:?}"
    );
    assert_eq!(
        reply.code(),
        VALIDATION_EXCEPTION,
        "case {case:?}: expected {VALIDATION_EXCEPTION}, got {reply:?}"
    );
    let stated = message(reply);
    assert_eq!(
        stated, MISSING_DATABASE_IDENTIFIER_MESSAGE,
        "case {case:?}: expected the refusal {MISSING_DATABASE_IDENTIFIER_MESSAGE:?}, got \
         {stated:?}"
    );
    assert!(
        reply.member("Database").is_none(),
        "case {case:?}: a refusal reports no database, got {reply:?}"
    );
}

/// RULE: the ids name a database only as the WHOLE path down to it, so every subset of
/// them that leaves part of the path out — enumerated here rather than listed by hand —
/// names no database and is refused in the words the service states that rule in, while
/// the whole path is served.
#[tokio::test]
async fn every_partial_path_of_ids_names_no_database() {
    let emulator = Emulator::new();
    register_all(&emulator).await;

    for registered in REGISTRATIONS {
        for database_id in registered.database_names {
            let members = path_members(registered, database_id);
            let whole = (1 << members.len()) - 1;
            for mask in 0..whole {
                let body = subset(&members, mask);
                let case = format!("{} of {:?}", label(&body), registered.application_id);
                let reply = get_database(&emulator, body).await;
                assert_names_no_database(&case, &reply);
            }

            // The whole path is what names the database, and it names the one held by
            // THAT application.
            let body = subset(&members, whole);
            let case = format!("{} of {:?}", label(&body), registered.application_id);
            let reply = get_database(&emulator, body).await;
            assert_eq!(
                reply.status, 200,
                "case {case:?}: expected 200 from GetDatabase, got {reply:?}"
            );
            for (member, want) in [
                ("ApplicationId", registered.application_id.to_string()),
                ("ComponentId", hana_component_id(registered.sid)),
                ("DatabaseId", (*database_id).to_string()),
                (
                    "Arn",
                    expected_arn(registered.application_id, database_id),
                ),
            ] {
                let actual = reply
                    .member("Database")
                    .and_then(|database| database.get(member))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                assert_eq!(
                    actual, want,
                    "case {case:?}: expected {member} {want:?}, got {actual:?} in {reply:?}"
                );
            }
        }
    }
}

/// RULE: a database's own ARN carries the whole path in one value, so it names the
/// database on its own — with any of the ids beside it, since those only narrow what the
/// reference resolves to.
#[tokio::test]
async fn a_database_arn_names_a_database_on_its_own() {
    let emulator = Emulator::new();
    register_all(&emulator).await;

    for registered in REGISTRATIONS {
        for database_id in registered.database_names {
            let arn = expected_arn(registered.application_id, database_id);
            let members = path_members(registered, database_id);
            // The ARN alone, and the ARN beside every subset of the ids.
            for mask in 0..(1 << members.len()) {
                let mut body = subset(&members, mask);
                body.as_object_mut()
                    .expect("a request body is a JSON object")
                    .insert("DatabaseArn".into(), json!(arn));
                let case = format!("{} of {:?}", label(&body), registered.application_id);
                let reply = get_database(&emulator, body).await;
                assert_eq!(
                    reply.status, 200,
                    "case {case:?}: expected 200 from GetDatabase, got {reply:?}"
                );
                let reported = reply
                    .member("Database")
                    .and_then(|database| database.get("Arn"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                assert_eq!(
                    reported, arn,
                    "case {case:?}: expected the database under Arn {arn:?}, got \
                     {reported:?} in {reply:?}"
                );
            }
        }
    }
}

/// RULE: naming a database and resolving one are two conditions, so a COMPLETE reference
/// that resolves to nothing is refused for what it names — never in the words of a
/// request that names nothing at all.
#[tokio::test]
async fn a_complete_reference_that_resolves_to_nothing_is_refused_for_what_it_names() {
    let emulator = Emulator::new();
    register_all(&emulator).await;

    let first = &REGISTRATIONS[0];
    let second = &REGISTRATIONS[1];
    // (how an assertion names the row, the request, the value the refusal has to name).
    let rows: Vec<(&str, Value, String)> = vec![
        (
            "a database id no registration named",
            json!({
                "ApplicationId": first.application_id,
                "ComponentId": hana_component_id(first.sid),
                "DatabaseId": "NOSUCHDB",
            }),
            "NOSUCHDB".to_string(),
        ),
        (
            "a database id held by another application",
            json!({
                "ApplicationId": second.application_id,
                "ComponentId": hana_component_id(second.sid),
                "DatabaseId": "TNT1",
            }),
            "TNT1".to_string(),
        ),
        (
            "the component of another application",
            json!({
                "ApplicationId": first.application_id,
                "ComponentId": hana_component_id(second.sid),
                "DatabaseId": "SYSTEMDB",
            }),
            "SYSTEMDB".to_string(),
        ),
        (
            "an application nothing registered",
            json!({
                "ApplicationId": "reference-rule-never-registered",
                "ComponentId": hana_component_id(first.sid),
                "DatabaseId": "SYSTEMDB",
            }),
            "reference-rule-never-registered".to_string(),
        ),
        (
            "an ARN no registration named",
            json!({"DatabaseArn": expected_arn(first.application_id, "GHOST")}),
            expected_arn(first.application_id, "GHOST"),
        ),
    ];

    for (case, body, named) in rows {
        let reply = get_database(&emulator, body).await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected 400 from GetDatabase, got {reply:?}"
        );
        assert_eq!(
            reply.code(),
            VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {reply:?}"
        );
        let stated = message(&reply);
        assert!(
            stated.contains(&named),
            "case {case:?}: expected the refusal to name {named:?}, got {stated:?}"
        );
        assert_ne!(
            stated, MISSING_DATABASE_IDENTIFIER_MESSAGE,
            "case {case:?}: a reference that names a database completely is not refused for \
             naming none, got {stated:?}"
        );
        assert!(
            reply.member("Database").is_none(),
            "case {case:?}: a refusal reports no database, got {reply:?}"
        );
    }
}
