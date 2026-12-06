// SPDX-License-Identifier: CC0-1.0

//! `ArchiveApplication` end to end over HTTP: what archiving an application WRITES, and
//! which requests name no application it can act on.
//!
//! THE RULE UNDER TEST: `ArchiveApplication` acts on one of the account's UNARCHIVED
//! applications — it records the archival status on that application's stored record,
//! leaves every other member of the record as it stood, and answers the record the store
//! now holds, which is the record every later reader reports. An `applicationID` that
//! names none of the account's unarchived applications — nothing at all, an application
//! another account holds, or one that is archived already — is the modelled
//! `ResourceNotFoundException` (404) with nothing written, and an archived application
//! then refuses every request that asks it to change with the modelled
//! `ConflictException` (409).
//!
//! Each assertion goes through the router's `dispatch`, so it exercises the same restJson1
//! deserialize → handle → serialize path a client drives, and the state is read back
//! through the service's own operations wherever an operation reports it. The harness
//! (`Mgn`) and the creation helpers are the ones `application_lifecycle.rs` and
//! `wave_application_membership.rs` define.

use serde_json::{json, Value};
use service_com_amazonaws_mgn_applicationmigrationservice::state::Application;

use crate::application_lifecycle::{error_code, Mgn, EMULATOR_ACCOUNT, OTHER_ACCOUNT, REGION};
use crate::wave_application_membership::{associate, create_application, create_wave};

/// The status the model states for `ArchiveApplication`
/// (`smithy_query(query="operation",operation="ArchiveApplication")`: `http.code` 200).
const ARCHIVE_STATUS: u16 = 200;

/// `CreateApplication`'s modelled success status.
const CREATE_STATUS: u16 = 201;

/// `ListApplications`' modelled success status.
const LIST_STATUS: u16 = 200;

/// The modelled refusal for an id the account holds no record of
/// (`ResourceNotFoundException`, `httpError` 404).
const NOT_FOUND: &str = "ResourceNotFoundException";
const NOT_FOUND_STATUS: u16 = 404;

/// The modelled refusal for a request that conflicts with a resource's current state
/// (`ConflictException`, `httpError` 409).
const CONFLICT: &str = "ConflictException";
const CONFLICT_STATUS: u16 = 409;

/// The modelled refusal for an account this service is not initialized in
/// (`UninitializedAccountException`, `httpError` 400).
const UNINITIALIZED: &str = "UninitializedAccountException";
const UNINITIALIZED_STATUS: u16 = 400;

/// An `applicationID` in the modelled shape (`^app-[0-9a-zA-Z]{17}$`) that no application
/// holds.
const ABSENT_APPLICATION_ID: &str = "app-ZZZZZZZZZZZZZZZZZ";

/// The sentence this service refuses a request that asks an archived application to change
/// with. It quotes no part of the request: the application is named by `resourceId`.
const ARCHIVED_MESSAGE: &str = "Cannot perform actions on an archived application";

/// One archival case: the `CreateApplication` body the record comes from, whether the
/// application is put in a wave before it is archived, and whether the archive call names
/// the served account explicitly.
struct Case {
    case: &'static str,
    create: Value,
    in_a_wave: bool,
    names_the_account: bool,
}

/// The class an archived record spans: what the application carries (name only, a
/// description, tags, the modelled maximum lengths), whether it is in a wave, and whether
/// the archive request names the served account. The recorded
/// `ArchiveApplication(applicationID=<one id>)` on a freshly created application is one row.
fn archival_cases() -> Vec<Case> {
    vec![
        Case {
            case: "name only",
            create: json!({"name": "billing-app"}),
            in_a_wave: false,
            names_the_account: false,
        },
        Case {
            case: "name, description and tags",
            create: json!({
                "name": "inventory",
                "description": "demo",
                "tags": {"env": "dev", "team": "migration"},
            }),
            in_a_wave: false,
            names_the_account: false,
        },
        Case {
            case: "an application that is in a wave",
            create: json!({"name": "SAP ERP  prod (wave 1)", "description": "line one"}),
            in_a_wave: true,
            names_the_account: false,
        },
        Case {
            case: "the archive request names the served account",
            create: json!({"name": "explicit-account"}),
            in_a_wave: false,
            names_the_account: true,
        },
        Case {
            // The modelled maxima: `name` @length 1..256, `description` @length 0..600.
            case: "the modelled maximum name and description",
            create: json!({"name": "n".repeat(256), "description": "d".repeat(600)}),
            in_a_wave: false,
            names_the_account: false,
        },
        Case {
            case: "a single-character name and an empty description",
            create: json!({"name": "a", "description": ""}),
            in_a_wave: false,
            names_the_account: false,
        },
    ]
}

/// `CreateApplication` with `request`, answering the created record.
async fn create(mgn: &Mgn, case: &str, request: &Value) -> Value {
    let (status, created) = mgn.call("CreateApplication", request).await;
    assert_eq!(
        status, CREATE_STATUS,
        "case {case:?}: CreateApplication expected {CREATE_STATUS}, got {status} with {created:?}"
    );
    created
}

/// `ArchiveApplication` for `request`, answering the status and the parsed body.
async fn archive(mgn: &Mgn, request: &Value) -> (u16, Value) {
    mgn.call("ArchiveApplication", request).await
}

/// The one application `application_id` names, as `ListApplications` reports it.
async fn listed(mgn: &Mgn, case: &str, application_id: &str) -> Value {
    let (status, body) = mgn
        .call(
            "ListApplications",
            &json!({"filters": {"applicationIDs": [application_id]}}),
        )
        .await;
    assert_eq!(
        status, LIST_STATUS,
        "case {case:?}: ListApplications expected {LIST_STATUS}, got {status} with {body:?}"
    );
    let items = body["items"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        items.len(),
        1,
        "case {case:?}: ListApplications must report exactly {application_id:?}, got {body:?}"
    );
    items[0].clone()
}

/// The `applicationID`s `ListApplications` selects with the `isArchived` filter set to
/// `archived`.
async fn ids_archived(mgn: &Mgn, case: &str, archived: bool) -> Vec<String> {
    let (status, body) = mgn
        .call(
            "ListApplications",
            &json!({"filters": {"isArchived": archived}}),
        )
        .await;
    assert_eq!(
        status, LIST_STATUS,
        "case {case:?}: ListApplications expected {LIST_STATUS}, got {status} with {body:?}"
    );
    body["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|item| item["applicationID"].as_str().map(ToString::to_string))
        .collect()
}

/// The `applicationID` of a record an operation answered.
fn id_of(case: &str, record: &Value) -> String {
    record["applicationID"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no applicationID in {record:?}"))
        .to_string()
}

/// Whether the stored application `application_id` names in the served account is archived,
/// read straight off the store for a case whose refusal leaves no operation able to report
/// it.
fn stored_is_archived(mgn: &Mgn, case: &str, application_id: &str) -> bool {
    mgn.store()
        .lock()
        .application_of(EMULATOR_ACCOUNT, application_id)
        .unwrap_or_else(|| panic!("case {case:?}: {application_id:?} is in the store"))
        .is_archived
}

/// Archiving records the status on the stored record and changes nothing else about it, and
/// every reader of the application reports what the archive answered.
#[tokio::test]
async fn archiving_records_the_status_on_the_record_every_reader_reports() {
    for Case {
        case,
        create: request,
        in_a_wave,
        names_the_account,
    } in archival_cases()
    {
        let mgn = Mgn::new();
        mgn.initialize().await;

        let created = create(&mgn, case, &request).await;
        let id = id_of(case, &created);
        if in_a_wave {
            let wave_id = create_wave(&mgn, case, "cutover-wave").await;
            associate(
                &mgn,
                case,
                &json!({"waveID": wave_id, "applicationIDs": [id.clone()]}),
            )
            .await;
        }

        let before = listed(&mgn, case, &id).await;
        assert_eq!(
            before["isArchived"],
            json!(false),
            "case {case:?}: a created application is not archived, got {before:?}"
        );

        let request = if names_the_account {
            json!({"applicationID": id, "accountID": EMULATOR_ACCOUNT})
        } else {
            json!({"applicationID": id})
        };
        let (status, archived) = archive(&mgn, &request).await;
        assert_eq!(
            status, ARCHIVE_STATUS,
            "case {case:?}: ArchiveApplication expected {ARCHIVE_STATUS}, got {status} with \
             {archived:?}"
        );
        assert_eq!(
            archived["isArchived"],
            json!(true),
            "case {case:?}: the archived record reports isArchived true, got {archived:?}"
        );

        // Only the archival status and the instant the record was last modified move.
        for member in [
            "applicationID",
            "arn",
            "name",
            "description",
            "tags",
            "waveID",
            "creationDateTime",
            "applicationAggregatedStatus",
        ] {
            assert_eq!(
                archived.get(member),
                before.get(member),
                "case {case:?}: archiving must leave {member} as it stood ({:?}), got {:?}",
                before.get(member),
                archived.get(member)
            );
        }
        // The model's `ISO8601DatetimeString`: 19..32 characters ending in `Z`. The
        // fraction is padded to a fixed width, so these strings order as their instants do
        // and the record was last modified no earlier than it was created.
        let last_modified = archived["lastModifiedDateTime"]
            .as_str()
            .unwrap_or("<absent>")
            .to_string();
        assert!(
            (19..=32).contains(&last_modified.len()) && last_modified.ends_with('Z'),
            "case {case:?}: lastModifiedDateTime must be an ISO8601 ...Z string of 19..32 \
             characters, got {last_modified:?}"
        );
        let created_at = before["creationDateTime"].as_str().unwrap_or("<absent>");
        assert!(
            last_modified.as_str() >= created_at,
            "case {case:?}: the archive records when it happened, no earlier than the \
             creation {created_at:?}, got {last_modified:?}"
        );

        // Every reader agrees with the record the archive answered.
        let after = listed(&mgn, case, &id).await;
        assert_eq!(
            after, archived,
            "case {case:?}: ListApplications must report the record ArchiveApplication \
             answered ({archived:?}), got {after:?}"
        );
        let archived_ids = ids_archived(&mgn, case, true).await;
        let unarchived_ids = ids_archived(&mgn, case, false).await;
        assert!(
            archived_ids.contains(&id),
            "case {case:?}: the isArchived=true filter must select {id:?}, got \
             {archived_ids:?}"
        );
        assert!(
            !unarchived_ids.contains(&id),
            "case {case:?}: the isArchived=false filter must not select {id:?}, got \
             {unarchived_ids:?}"
        );
    }
}

/// An `applicationID` that names none of the account's UNARCHIVED applications is the
/// modelled missing-resource refusal, and the store is left exactly as it was: an id
/// nothing holds, an application another account holds, and an application that is archived
/// already are the same refusal.
#[tokio::test]
async fn an_id_naming_no_unarchived_application_of_the_account_is_refused() {
    let case = "no unarchived application";
    let mgn = Mgn::new();
    mgn.initialize().await;

    // One archived application: archived through the operation under test, so the row
    // below asks for a status the record already carries.
    let archived_id = create_application(&mgn, case, "retired").await;
    let (status, archived) = archive(&mgn, &json!({"applicationID": archived_id})).await;
    assert_eq!(
        status, ARCHIVE_STATUS,
        "case {case:?}: the first ArchiveApplication expected {ARCHIVE_STATUS}, got {status} \
         with {archived:?}"
    );
    let archived_record = listed(&mgn, case, &archived_id).await;

    // An application of ANOTHER account is not this account's to archive, exactly as an id
    // nothing holds is not. No sequence of calls can put it there, so it is seeded.
    let other_account_application = "app-00000000000000001";
    {
        let store = mgn.store();
        let mut state = store.lock();
        let stored = state.insert_application(Application {
            application_id: other_account_application.to_string(),
            arn: format!(
                "arn:aws:mgn:{REGION}:{OTHER_ACCOUNT}:application/{other_account_application}"
            ),
            name: "another account's application".to_string(),
            account_id: OTHER_ACCOUNT.to_string(),
            ..Application::default()
        });
        assert!(stored, "seeding the other account's application must store it");
    }

    let rows: Vec<(&str, &str)> = vec![
        ("an applicationID nothing holds", ABSENT_APPLICATION_ID),
        (
            "an application another account holds",
            other_account_application,
        ),
        ("an application that is archived already", &archived_id),
    ];

    for (row, requested) in rows {
        let (status, error_type, answer) = mgn
            .call_reporting_error_type("ArchiveApplication", &json!({"applicationID": requested}))
            .await;
        assert_eq!(
            (status, error_code(&answer)),
            (NOT_FOUND_STATUS, NOT_FOUND),
            "case {row:?}: expected {NOT_FOUND_STATUS} {NOT_FOUND}, got {status} with {answer:?}"
        );
        assert_eq!(
            error_type.as_deref().map(|value| value
                .rsplit_once('#')
                .map_or(value, |(_namespace, name)| name)
                .to_string()),
            Some(NOT_FOUND.to_string()),
            "case {row:?}: the answer's error type header must name {NOT_FOUND}, got \
             {error_type:?}"
        );
        // The refusal names the kind and the id the request asked for.
        assert_eq!(
            answer["message"].as_str(),
            Some(format!("Application with Id: '{requested}' was not found").as_str()),
            "case {row:?}: the refusal names the kind and the requested id, got {:?}",
            answer["message"]
        );
        assert_eq!(
            answer["resourceId"].as_str(),
            Some(requested),
            "case {row:?}: the refusal's resourceId is the requested id, got {:?}",
            answer["resourceId"]
        );
    }

    // Refused whole: the archived application is exactly the record the first archive
    // left, so a refused second archive moved neither its status nor its timestamp, and
    // the other account's application is untouched.
    assert_eq!(
        listed(&mgn, case, &archived_id).await,
        archived_record,
        "case {case:?}: a refused archive must leave the record exactly as it was"
    );
    assert!(
        !mgn.store()
            .lock()
            .application_of(OTHER_ACCOUNT, other_account_application)
            .expect("the seeded application is in the store")
            .is_archived,
        "case {case:?}: a refused archive must not archive another account's application"
    );
}

/// An archived application refuses every request that asks it to change, with the modelled
/// conflict and the sentence this service words it in.
#[tokio::test]
async fn an_archived_application_refuses_every_request_that_asks_it_to_change() {
    let case = "archived application";
    let mgn = Mgn::new();
    mgn.initialize().await;

    let wave_id = create_wave(&mgn, case, "cutover-wave").await;
    let id = create_application(&mgn, case, "retired").await;
    let (status, archived) = archive(&mgn, &json!({"applicationID": id})).await;
    assert_eq!(
        status, ARCHIVE_STATUS,
        "case {case:?}: ArchiveApplication expected {ARCHIVE_STATUS}, got {status} with \
         {archived:?}"
    );
    let archived_record = listed(&mgn, case, &id).await;

    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "a rename",
            "UpdateApplication",
            json!({"applicationID": id, "name": "renamed"}),
        ),
        (
            "a new description",
            "UpdateApplication",
            json!({"applicationID": id, "description": "re-opened"}),
        ),
        (
            "joining a wave",
            "AssociateApplications",
            json!({"waveID": wave_id, "applicationIDs": [id]}),
        ),
        (
            "leaving a wave",
            "DisassociateApplications",
            json!({"waveID": wave_id, "applicationIDs": [id]}),
        ),
    ];

    for (row, operation, request) in rows {
        let (status, answer) = mgn.call(operation, &request).await;
        assert_eq!(
            (status, error_code(&answer)),
            (CONFLICT_STATUS, CONFLICT),
            "case {row:?}: {operation} on an archived application expected {CONFLICT_STATUS} \
             {CONFLICT}, got {status} with {answer:?}"
        );
        assert_eq!(
            answer["message"].as_str(),
            Some(ARCHIVED_MESSAGE),
            "case {row:?}: the refusal is worded {ARCHIVED_MESSAGE:?}, got {:?}",
            answer["message"]
        );
        assert_eq!(
            listed(&mgn, case, &id).await,
            archived_record,
            "case {row:?}: a refused request must leave the record exactly as it was"
        );
    }
}

/// The account gate is read ahead of the record: an account this service is not initialized
/// in is told so, whichever `applicationID` the request names, and nothing is archived.
#[tokio::test]
async fn an_uninitialized_account_is_refused_before_the_application_is_read() {
    let case = "account gate";
    let mgn = Mgn::new();
    mgn.initialize().await;
    let id = create_application(&mgn, case, "known").await;

    // An account this emulator does not serve has nothing initialized for it.
    let (status, answer) = archive(
        &mgn,
        &json!({"applicationID": id, "accountID": OTHER_ACCOUNT}),
    )
    .await;
    assert_eq!(
        (status, error_code(&answer)),
        (UNINITIALIZED_STATUS, UNINITIALIZED),
        "case {case:?}: an account this emulator does not serve must be refused by the gate, \
         got {status} with {answer:?}"
    );

    // Taking the served account's initialization back out closes the gate for it too, and
    // the gate answers ahead of the id: even a request naming nothing refused for the id.
    mgn.withdraw_initialization();
    for (row, requested) in [
        ("an application the account holds", id.as_str()),
        ("an applicationID nothing holds", ABSENT_APPLICATION_ID),
    ] {
        let (status, answer) = archive(&mgn, &json!({"applicationID": requested})).await;
        assert_eq!(
            (status, error_code(&answer)),
            (UNINITIALIZED_STATUS, UNINITIALIZED),
            "case {row:?}: expected {UNINITIALIZED_STATUS} {UNINITIALIZED}, got {status} with \
             {answer:?}"
        );
    }
    assert!(
        !stored_is_archived(&mgn, case, &id),
        "case {case:?}: a request the account gate refused must archive nothing"
    );
}
