// SPDX-License-Identifier: CC0-1.0

//! Wave membership, end to end over HTTP: `AssociateApplications` and
//! `DisassociateApplications`.
//!
//! THE RULE UNDER TEST: wave membership is a single-valued property of the APPLICATION
//! record, so associating records the named wave on each named application — one already
//! in another wave moves, one already in this wave is untouched — and disassociating
//! clears it on exactly the applications that wave holds. Both answer the modelled empty
//! success (HTTP 200, a response shape that declares no member), both resolve the wave and
//! every application in the account the request acts on BEFORE writing anything, refusing
//! an id that account holds no record of with `ResourceNotFoundException` (404), and both
//! are `@idempotent`: a repeat of the same request answers the same success and changes
//! nothing.
//!
//! The rows differ along what the rule generalises over: how many applications one call
//! names (one, several, a subset, the modelled maximum), whether the list repeats an id,
//! whether the applications start in no wave or in another one, and whether the request
//! names the served account explicitly. Membership is read back through this service's own
//! operations — `ListApplications`' `waveID` and the `totalApplications` a wave counts from
//! its applications — so what is asserted is the state a later caller sees.
//!
//! Every assertion goes through the router's `dispatch`, so it exercises the same restJson1
//! deserialize → handle → serialize path a client drives. The harness (`Mgn`, `error_code`,
//! the account constants) is the one `application_lifecycle.rs` defines.

use serde_json::{json, Value};
use service_com_amazonaws_mgn_applicationmigrationservice::state::Application;

use crate::application_lifecycle::{error_code, Mgn, EMULATOR_ACCOUNT, OTHER_ACCOUNT, REGION};

/// The status the model states for a membership change
/// (`smithy_query(query="operation",operation="AssociateApplications")`: `http.code` 200).
const SUCCESS_STATUS: u16 = 200;

/// The modelled refusal for an id the account holds no record of, and its status
/// (`ResourceNotFoundException`, `httpError` 404).
const NOT_FOUND: &str = "ResourceNotFoundException";
const NOT_FOUND_STATUS: u16 = 404;

/// The modelled refusal for a request that conflicts with a resource's current state
/// (`ConflictException`, `httpError` 409).
const CONFLICT: &str = "ConflictException";
const CONFLICT_STATUS: u16 = 409;

/// The modelled refusal for an account this service is not initialized in.
const UNINITIALIZED: &str = "UninitializedAccountException";
const UNINITIALIZED_STATUS: u16 = 400;

/// The code MGN's REST front end refuses a body that fails a modelled member constraint
/// with — the `applicationIDs` `@length` 1..50 is such a constraint.
const BAD_REQUEST: &str = "BadRequestException";
const BAD_REQUEST_STATUS: u16 = 400;

/// The most `applicationIDs` one call may carry
/// (`smithy_query(query="operation",operation="AssociateApplications")`: `applicationIDs`
/// `@length` 1..50).
const MAX_APPLICATION_IDS: usize = 50;

/// A `waveID` in the modelled shape (`^wave-[0-9a-zA-Z]{17}$`) that no wave holds.
const ABSENT_WAVE_ID: &str = "wave-zzzzzzzzzzzzzzzzz";

/// An `applicationID` in the modelled shape (`^app-[0-9a-zA-Z]{17}$`) that no application
/// holds.
const ABSENT_APPLICATION_ID: &str = "app-zzzzzzzzzzzzzzzzz";

/// POST `/<operation>`, answering the status and the RAW body bytes, so an answer that
/// carries no member is checked as the absence of one rather than as a parse.
async fn membership_call(mgn: &Mgn, operation: &str, body: &Value) -> (u16, Vec<u8>) {
    let (status, _, raw) = mgn
        .call_http_raw("POST", &format!("/{operation}"), Some(body))
        .await;
    (status, raw)
}

/// Assert `operation` answered the modelled empty success: the status the model states and
/// a body carrying no member at all.
fn assert_empty_success(case: &str, operation: &str, status: u16, raw: &[u8]) {
    let text = String::from_utf8_lossy(raw).to_string();
    assert_eq!(
        status, SUCCESS_STATUS,
        "case {case:?}: {operation} expected {SUCCESS_STATUS}, got {status} with {text:?}"
    );
    let carries_no_member = raw.is_empty()
        || serde_json::from_slice::<Value>(raw)
            .ok()
            .and_then(|body| body.as_object().map(serde_json::Map::is_empty))
            .unwrap_or(false);
    assert!(
        carries_no_member,
        "case {case:?}: {operation}'s modelled response declares no member, so its answer \
         carries none, got {text:?}"
    );
}

/// `AssociateApplications`, asserting the modelled empty success.
pub(crate) async fn associate(mgn: &Mgn, case: &str, body: &Value) {
    let (status, raw) = membership_call(mgn, "AssociateApplications", body).await;
    assert_empty_success(case, "AssociateApplications", status, &raw);
}

/// `DisassociateApplications`, asserting the modelled empty success.
pub(crate) async fn disassociate(mgn: &Mgn, case: &str, body: &Value) {
    let (status, raw) = membership_call(mgn, "DisassociateApplications", body).await;
    assert_empty_success(case, "DisassociateApplications", status, &raw);
}

/// The one application `application_id` names, as `ListApplications` reports it.
async fn application(mgn: &Mgn, case: &str, application_id: &str) -> Value {
    let (status, listed) = mgn
        .call(
            "ListApplications",
            &json!({"filters": {"applicationIDs": [application_id]}}),
        )
        .await;
    assert_eq!(
        status, SUCCESS_STATUS,
        "case {case:?}: ListApplications expected {SUCCESS_STATUS}, got {status} with {listed:?}"
    );
    let items = listed["items"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        items.len(),
        1,
        "case {case:?}: ListApplications must report exactly the application \
         {application_id:?}, got {listed:?}"
    );
    items[0].clone()
}

/// The `waveID` the stored application reports, or `None` when it is in no wave.
pub(crate) async fn wave_of(mgn: &Mgn, case: &str, application_id: &str) -> Option<String> {
    application(mgn, case, application_id).await["waveID"]
        .as_str()
        .map(ToString::to_string)
}

/// The application's `lastModifiedDateTime`, for the rule that a membership a call did not
/// change leaves the record exactly as it was.
pub(crate) async fn last_modified(mgn: &Mgn, case: &str, application_id: &str) -> String {
    application(mgn, case, application_id).await["lastModifiedDateTime"]
        .as_str()
        .unwrap_or("<absent>")
        .to_string()
}

/// The `totalApplications` the wave reports — counted from the applications assigned to it.
pub(crate) async fn total_applications(mgn: &Mgn, case: &str, wave_id: &str) -> i64 {
    let (status, listed) = mgn
        .call("ListWaves", &json!({"filters": {"waveIDs": [wave_id]}}))
        .await;
    assert_eq!(
        status, SUCCESS_STATUS,
        "case {case:?}: ListWaves expected {SUCCESS_STATUS}, got {status} with {listed:?}"
    );
    listed["items"][0]["waveAggregatedStatus"]["totalApplications"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: no totalApplications in {listed:?}"))
}

/// `CreateWave`, answering the minted `waveID`.
pub(crate) async fn create_wave(mgn: &Mgn, case: &str, name: &str) -> String {
    let (status, wave) = mgn.call("CreateWave", &json!({"name": name})).await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateWave expected 201, got {status} with {wave:?}"
    );
    wave["waveID"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no waveID in {wave:?}"))
        .to_string()
}

/// `CreateApplication`, answering the minted `applicationID`.
pub(crate) async fn create_application(mgn: &Mgn, case: &str, name: &str) -> String {
    let (status, created) = mgn
        .call("CreateApplication", &json!({"name": name}))
        .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApplication expected 201, got {status} with {created:?}"
    );
    assert!(
        created["waveID"].is_null(),
        "case {case:?}: a created application is in no wave, got {:?}",
        created["waveID"]
    );
    created["applicationID"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no applicationID in {created:?}"))
        .to_string()
}

/// One membership case: how many applications the account holds, which of them (by index,
/// repeats allowed) one call names, and whether the request names the served account.
struct Case {
    case: &'static str,
    applications: usize,
    picks: Vec<usize>,
    names_the_account: bool,
}

/// The class a membership request spans: one application, several, a subset of the
/// account's, the same id twice in one list, and a request that names the served account
/// explicitly. The recorded `AssociateApplications(waveID=…, applicationIDs=[one id])` is
/// one row.
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "one application",
            applications: 1,
            picks: vec![0],
            names_the_account: false,
        },
        Case {
            case: "three applications in one call",
            applications: 3,
            picks: vec![0, 1, 2],
            names_the_account: false,
        },
        Case {
            case: "a subset of the account's applications",
            applications: 4,
            picks: vec![1, 3],
            names_the_account: false,
        },
        Case {
            case: "the same application twice in one list",
            applications: 2,
            picks: vec![0, 0],
            names_the_account: false,
        },
        Case {
            case: "explicit accountID — the caller's own account",
            applications: 2,
            picks: vec![0, 1],
            names_the_account: true,
        },
    ]
}

/// Associating records the wave on every application the call names, idempotently; the
/// membership is what `ListApplications` reports and what the wave counts, and
/// disassociating takes it back out.
#[tokio::test]
async fn membership_round_trips_through_state_for_every_shape_of_request() {
    for Case {
        case,
        applications,
        picks,
        names_the_account,
    } in cases()
    {
        let mgn = Mgn::new();
        mgn.initialize().await;

        let wave_id = create_wave(&mgn, case, "cutover-wave").await;
        let mut ids = Vec::new();
        for index in 0..applications {
            ids.push(create_application(&mgn, case, &format!("app-{index}")).await);
        }
        let named: Vec<String> = picks.iter().map(|index| ids[*index].clone()).collect();
        let mut distinct: Vec<String> = Vec::new();
        for id in &named {
            if !distinct.contains(id) {
                distinct.push(id.clone());
            }
        }

        let mut request = json!({"waveID": wave_id, "applicationIDs": named});
        if names_the_account {
            request["accountID"] = json!(EMULATOR_ACCOUNT);
        }

        associate(&mgn, case, &request).await;

        for id in &distinct {
            assert_eq!(
                wave_of(&mgn, case, id).await.as_deref(),
                Some(wave_id.as_str()),
                "case {case:?}: application {id:?} must report the wave it was associated to"
            );
        }
        for id in ids.iter().filter(|id| !distinct.contains(id)) {
            assert_eq!(
                wave_of(&mgn, case, id).await,
                None,
                "case {case:?}: application {id:?} was not named, so it stays in no wave"
            );
        }
        assert_eq!(
            total_applications(&mgn, case, &wave_id).await,
            distinct.len() as i64,
            "case {case:?}: the wave counts exactly the applications associated to it"
        );
        // The membership is also selectable by wave, which is how a client finds a wave's
        // applications.
        let (_, by_wave) = mgn
            .call(
                "ListApplications",
                &json!({"filters": {"waveIDs": [wave_id]}}),
            )
            .await;
        assert_eq!(
            by_wave["items"].as_array().map(Vec::len),
            Some(distinct.len()),
            "case {case:?}: the waveIDs filter must select the wave's applications, got \
             {by_wave:?}"
        );

        // `@idempotent`: the same call again answers the same success and changes nothing —
        // not the membership, and not the records' own timestamps.
        let mut stamps = Vec::new();
        for id in &distinct {
            stamps.push(last_modified(&mgn, case, id).await);
        }
        associate(&mgn, case, &request).await;
        for (id, stamp) in distinct.iter().zip(&stamps) {
            assert_eq!(
                wave_of(&mgn, case, id).await.as_deref(),
                Some(wave_id.as_str()),
                "case {case:?}: a repeat must leave application {id:?} in the wave"
            );
            assert_eq!(
                &last_modified(&mgn, case, id).await,
                stamp,
                "case {case:?}: a repeat changed nothing about application {id:?}, so its \
                 lastModifiedDateTime must stand"
            );
        }
        assert_eq!(
            total_applications(&mgn, case, &wave_id).await,
            distinct.len() as i64,
            "case {case:?}: a repeat must not count an application twice"
        );

        // The teardown path: disassociating takes exactly those applications back out, and
        // repeating it changes nothing either.
        disassociate(&mgn, case, &request).await;
        for id in &distinct {
            assert_eq!(
                wave_of(&mgn, case, id).await,
                None,
                "case {case:?}: application {id:?} must be in no wave after disassociation"
            );
        }
        assert_eq!(
            total_applications(&mgn, case, &wave_id).await,
            0,
            "case {case:?}: the wave holds no application after disassociation"
        );
        let cleared: Vec<String> = {
            let mut cleared = Vec::new();
            for id in &distinct {
                cleared.push(last_modified(&mgn, case, id).await);
            }
            cleared
        };
        disassociate(&mgn, case, &request).await;
        for (id, stamp) in distinct.iter().zip(&cleared) {
            assert_eq!(
                (
                    wave_of(&mgn, case, id).await,
                    last_modified(&mgn, case, id).await
                ),
                (None, stamp.clone()),
                "case {case:?}: a repeated disassociation must change nothing about \
                 application {id:?}"
            );
        }
    }
}

/// An application belongs to ONE wave: associating it to another one moves it, and
/// disassociating it from a wave that does not hold it leaves it where it is.
#[tokio::test]
async fn an_application_belongs_to_one_wave_and_moves_between_them() {
    let case = "move between waves";
    let mgn = Mgn::new();
    mgn.initialize().await;

    let first = create_wave(&mgn, case, "wave-one").await;
    let second = create_wave(&mgn, case, "wave-two").await;
    let application_id = create_application(&mgn, case, "mover").await;
    let request = |wave: &str| json!({"waveID": wave, "applicationIDs": [application_id]});

    associate(&mgn, case, &request(&first)).await;
    assert_eq!(
        wave_of(&mgn, case, &application_id).await.as_deref(),
        Some(first.as_str()),
        "case {case:?}: the application must be in the first wave"
    );

    // A disassociation naming the OTHER wave does not hold it, so nothing changes.
    let stamp = last_modified(&mgn, case, &application_id).await;
    disassociate(&mgn, case, &request(&second)).await;
    assert_eq!(
        (
            wave_of(&mgn, case, &application_id).await,
            last_modified(&mgn, case, &application_id).await
        ),
        (Some(first.clone()), stamp),
        "case {case:?}: disassociating from a wave that does not hold the application must \
         leave its membership alone"
    );

    // Associating it to the second wave moves it: it is in the second and in no other.
    associate(&mgn, case, &request(&second)).await;
    assert_eq!(
        wave_of(&mgn, case, &application_id).await.as_deref(),
        Some(second.as_str()),
        "case {case:?}: the application must have moved to the second wave"
    );
    assert_eq!(
        (
            total_applications(&mgn, case, &first).await,
            total_applications(&mgn, case, &second).await
        ),
        (0, 1),
        "case {case:?}: the application counts in the wave it moved to, and only there"
    );
}

/// The modelled refusals: an id the account holds no record of is `ResourceNotFoundException`
/// (404), and nothing is written for a request that carries one.
#[tokio::test]
async fn an_id_the_account_does_not_hold_is_refused_and_writes_nothing() {
    let mgn = Mgn::new();
    mgn.initialize().await;

    let case = "modelled refusals";
    let wave_id = create_wave(&mgn, case, "cutover-wave").await;
    let application_id = create_application(&mgn, case, "known").await;

    // An application of ANOTHER account is not this account's to associate, exactly as an
    // id nothing holds is not.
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

    // (case, the request, the id the refusal names)
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "a waveID nothing holds",
            json!({"waveID": ABSENT_WAVE_ID, "applicationIDs": [application_id]}),
            ABSENT_WAVE_ID,
        ),
        (
            "an applicationID nothing holds",
            json!({"waveID": wave_id, "applicationIDs": [ABSENT_APPLICATION_ID]}),
            ABSENT_APPLICATION_ID,
        ),
        (
            "a known id and an unknown one in one list",
            json!({
                "waveID": wave_id,
                "applicationIDs": [application_id, ABSENT_APPLICATION_ID],
            }),
            ABSENT_APPLICATION_ID,
        ),
        (
            "an application of another account",
            json!({"waveID": wave_id, "applicationIDs": [other_account_application]}),
            other_account_application,
        ),
    ];

    // The kind the refusal names is the modelled resource shape's own name.
    let kind = |id: &str| {
        if id.starts_with("wave-") {
            "Wave"
        } else {
            "Application"
        }
    };

    for operation in ["AssociateApplications", "DisassociateApplications"] {
        for (row, request, missing) in &rows {
            let case = format!("{operation} / {row}");
            let (status, answer) = mgn.call(operation, request).await;
            assert_eq!(
                (status, error_code(&answer)),
                (NOT_FOUND_STATUS, NOT_FOUND),
                "case {case:?}: expected {NOT_FOUND_STATUS} {NOT_FOUND}, got {status} with \
                 {answer:?}"
            );
            assert_eq!(
                answer["message"].as_str(),
                Some(format!("{} with Id: '{missing}' was not found", kind(missing)).as_str()),
                "case {case:?}: the refusal names the kind and the requested id, got {:?}",
                answer["message"]
            );
            // Refused whole: the application the request DID resolve is untouched.
            assert_eq!(
                wave_of(&mgn, &case, &application_id).await,
                None,
                "case {case:?}: a refused request must write no membership"
            );
        }
    }
}

/// An archived wave or application conflicts with a membership change: an archived record
/// is not modifiable, so the request is `ConflictException` (409) and nothing is written.
#[tokio::test]
async fn an_archived_resource_conflicts_with_a_membership_change() {
    let case = "archived resources";
    let mgn = Mgn::new();
    mgn.initialize().await;

    let wave_id = create_wave(&mgn, case, "cutover-wave").await;
    let archived_wave = create_wave(&mgn, case, "retired-wave").await;
    let application_id = create_application(&mgn, case, "live").await;
    let archived_application = create_application(&mgn, case, "retired").await;
    {
        let store = mgn.store();
        let mut state = store.lock();
        state
            .waves
            .get_mut(&archived_wave)
            .expect("the created wave is in the store")
            .is_archived = true;
        state
            .application_of_mut(EMULATOR_ACCOUNT, &archived_application)
            .expect("the created application is in the store")
            .is_archived = true;
    }

    let rows: Vec<(&str, Value)> = vec![
        (
            "an archived wave",
            json!({"waveID": archived_wave, "applicationIDs": [application_id]}),
        ),
        (
            "an archived application",
            json!({"waveID": wave_id, "applicationIDs": [archived_application]}),
        ),
        (
            "a live application and an archived one in one list",
            json!({
                "waveID": wave_id,
                "applicationIDs": [application_id, archived_application],
            }),
        ),
    ];

    for operation in ["AssociateApplications", "DisassociateApplications"] {
        for (row, request) in &rows {
            let case = format!("{operation} / {row}");
            let (status, answer) = mgn.call(operation, request).await;
            assert_eq!(
                (status, error_code(&answer)),
                (CONFLICT_STATUS, CONFLICT),
                "case {case:?}: expected {CONFLICT_STATUS} {CONFLICT}, got {status} with \
                 {answer:?}"
            );
            assert_eq!(
                wave_of(&mgn, &case, &application_id).await,
                None,
                "case {case:?}: a refused request must write no membership"
            );
        }
    }
}

/// The account gate is read ahead of every per-resource check: an account this service is
/// not initialized in is told so, whichever ids the request names.
#[tokio::test]
async fn an_uninitialized_account_is_refused_ahead_of_every_resource_check() {
    let case = "account gate";
    let mgn = Mgn::new();
    mgn.initialize().await;
    let wave_id = create_wave(&mgn, case, "cutover-wave").await;
    let application_id = create_application(&mgn, case, "known").await;

    for operation in ["AssociateApplications", "DisassociateApplications"] {
        // An account this emulator does not serve has nothing initialized for it.
        let (status, answer) = mgn
            .call(
                operation,
                &json!({
                    "waveID": wave_id,
                    "applicationIDs": [application_id],
                    "accountID": OTHER_ACCOUNT,
                }),
            )
            .await;
        assert_eq!(
            (status, error_code(&answer)),
            (UNINITIALIZED_STATUS, UNINITIALIZED),
            "case {case:?}: {operation} on an account this emulator does not serve must be \
             refused by the gate, got {status} with {answer:?}"
        );
    }

    // Taking the served account's initialization back out closes the gate for it too, and
    // the gate answers ahead of the ids: even a request naming nothing that exists is told
    // about the account.
    mgn.withdraw_initialization();
    for operation in ["AssociateApplications", "DisassociateApplications"] {
        let (status, answer) = mgn
            .call(
                operation,
                &json!({
                    "waveID": ABSENT_WAVE_ID,
                    "applicationIDs": [ABSENT_APPLICATION_ID],
                }),
            )
            .await;
        assert_eq!(
            (status, error_code(&answer)),
            (UNINITIALIZED_STATUS, UNINITIALIZED),
            "case {case:?}: {operation} on an uninitialized account must be refused by the \
             gate ahead of the resource lookup, got {status} with {answer:?}"
        );
    }
}

/// The modelled `applicationIDs` length: a call carrying the maximum associates every one
/// of them, and a list outside 1..50 is refused by the front end before the handler.
#[tokio::test]
async fn the_modelled_application_id_list_bounds_hold() {
    let case = "applicationIDs length";
    let mgn = Mgn::new();
    mgn.initialize().await;

    let wave_id = create_wave(&mgn, case, "cutover-wave").await;
    let mut ids = Vec::new();
    for index in 0..MAX_APPLICATION_IDS {
        ids.push(create_application(&mgn, case, &format!("app-{index}")).await);
    }

    // The upper bound: 50 ids in one call, every one of them associated.
    associate(
        &mgn,
        case,
        &json!({"waveID": wave_id, "applicationIDs": ids}),
    )
    .await;
    assert_eq!(
        total_applications(&mgn, case, &wave_id).await,
        MAX_APPLICATION_IDS as i64,
        "case {case:?}: a call at the modelled maximum must associate every application it \
         names"
    );

    // One past each bound: an empty list is below the minimum, and 51 ids above the
    // maximum. Both are refusals of the body, not of a resource.
    let mut too_many: Vec<String> = ids.clone();
    too_many.push(ABSENT_APPLICATION_ID.to_string());
    for operation in ["AssociateApplications", "DisassociateApplications"] {
        for (row, list) in [
            ("an empty applicationIDs list", Vec::new()),
            ("one id past the modelled maximum", too_many.clone()),
        ] {
            let case = format!("{operation} / {row}");
            let (status, answer) = mgn
                .call(operation, &json!({"waveID": wave_id, "applicationIDs": list}))
                .await;
            assert_eq!(
                (status, error_code(&answer)),
                (BAD_REQUEST_STATUS, BAD_REQUEST),
                "case {case:?}: expected {BAD_REQUEST_STATUS} {BAD_REQUEST}, got {status} with \
                 {answer:?}"
            );
        }
    }

    // The refused calls changed nothing: every application the successful call placed is
    // still in the wave.
    assert_eq!(
        total_applications(&mgn, case, &wave_id).await,
        MAX_APPLICATION_IDS as i64,
        "case {case:?}: a refused request must leave the membership as it was"
    );

    // And the teardown takes all 50 back out in one call.
    disassociate(
        &mgn,
        case,
        &json!({"waveID": wave_id, "applicationIDs": ids}),
    )
    .await;
    assert_eq!(
        total_applications(&mgn, case, &wave_id).await,
        0,
        "case {case:?}: disassociating every named application empties the wave"
    );
}
