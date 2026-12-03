// SPDX-License-Identifier: CC0-1.0

//! The Lightsail for Research gate on the GUI (Amazon DCV) session operations,
//! driven over the wire through the same front door a client uses.
//!
//! The rule under test: a GUI session belongs to a Lightsail for Research virtual
//! computer, so an operation that acts on such a session applies only to a
//! computer that IS one — a computer created from a blueprint the Lightsail for
//! Research catalog publishes, which is the category the create stamps on the
//! record ("This parameter only applies to Lightsail for Research resources", the
//! modelled `Blueprint$appCategory`). A call naming a computer that is not one is
//! refused with the modelled 400 `InvalidInputException`, carrying the
//! exception's own name in the body `code` and the message `<resourceName> isn't
//! a Lightsail for Research resource.`, and it records nothing: no session on the
//! computer and no entry in its log. The refusal holds for every GUI-session
//! operation — starting a session, reporting its access details and terminating
//! it — and whatever state the computer is in, because it is about what the
//! computer IS rather than what it is doing. A computer that IS a Research
//! resource is served, which is what the sibling suites
//! (`gui_session_start.rs`, `gui_session_access_details.rs`,
//! `gui_session_stop.rs`) are about.
//!
//! The order of the checks is part of the rule: a name no computer is stored
//! under is still the service's `DoesNotExist` envelope, because the gate is
//! about the computer the name resolved to.
//!
//! Each case is a TABLE whose rows differ along what the rule generalises over:
//! the operation called, the computer's blueprint platform, its bundle size, its
//! Region, its IP address type, its lifecycle state, and the form of the name the
//! message echoes.
//!
//! The harness and the computer table are the ones `instance_lifecycle.rs` and
//! `gui_session_start.rs` already have.

use serde_json::{json, Value};
use service_com_amazonaws_lightsail_lightsail_20161128::state as lightsail_state;

use crate::gui_session_start::{
    as_research_computer, create_body, stored_session, HOST, ROWS,
};
use crate::instance_lifecycle::{error_code, wait_for_state, Emulator};

/// Every operation that acts on a virtual computer's GUI session, with the
/// `operationType` an accepted call of it appends to the log.
///
/// SOURCE: the modelled operations taking a `resourceName` and acting on a GUI
/// session (`smithy_query(query="operation",operation="StartGUISession,\
/// CreateGUISessionAccessDetails,StopGUISession")`), each modelling
/// `InvalidInputException` (HTTP 400). `CreateGUISessionAccessDetails` logs
/// nothing at all — it reports — which `None` says.
const GUI_SESSION_OPERATIONS: &[(&str, Option<&str>)] = &[
    ("StartGUISession", Some("StartGUISession")),
    ("CreateGUISessionAccessDetails", None),
    ("StopGUISession", Some("StopGUISession")),
];

/// The wire error and the body `code` the refusal carries.
const INVALID_INPUT: &str = "InvalidInputException";

/// The refusal AWS answers a GUI-session call naming a computer that is not a
/// Lightsail for Research resource: the fixed sentence after the name the request
/// carried.
fn refusal_message(resource_name: &str) -> String {
    format!("{resource_name} isn't a Lightsail for Research resource.")
}

/// Assert the answer to a GUI-session call on a computer that is not a Lightsail
/// for Research resource.
fn assert_refused(case: &str, status: u16, body: &Value, name: &str) {
    let want = refusal_message(name);
    assert_eq!(
        status, 400,
        "case {case}: expected HTTP 400, got {status} {body:?}"
    );
    assert_eq!(
        error_code(body),
        INVALID_INPUT,
        "case {case}: expected the wire error {INVALID_INPUT}, got {body:?}"
    );
    assert_eq!(
        body["code"].as_str(),
        Some(INVALID_INPUT),
        "case {case}: expected the body code {INVALID_INPUT}, got {body:?}"
    );
    assert_eq!(
        body["message"].as_str(),
        Some(want.as_str()),
        "case {case}: expected the message {want:?}, got {body:?}"
    );
}

/// Every `operationType` the operation log holds for `name`.
async fn logged_types(emulator: &Emulator, region: &str, name: &str) -> Vec<String> {
    let body = emulator
        .ok_at(
            Some(HOST),
            Some(region),
            "GetOperationsForResource",
            json!({"resourceName": name}),
        )
        .await;
    body["operations"]
        .as_array()
        .unwrap_or_else(|| panic!("case reading the log of {name}: expected a list, got {body:?}"))
        .iter()
        .filter_map(|entry| entry["operationType"].as_str().map(str::to_string))
        .collect()
}

/// RULE: every GUI-session operation refuses a virtual computer that is not a
/// Lightsail for Research resource, and records nothing when it does.
#[tokio::test]
async fn every_gui_session_operation_refuses_a_computer_that_is_not_a_research_resource() {
    let emulator = Emulator::new();

    for row in ROWS {
        // The names differ along length, case, digits and separators as well as
        // the row's own computer, because the message echoes the name the request
        // carried: each is admitted by the modelled `ResourceName` pattern
        // (`^\w[\w\-]*\w$`).
        let names = [
            format!("{}-gate", row.name),
            format!("{}_GATE_2", row.name).replace('-', "_"),
        ];
        for name in &names {
            emulator
                .ok_at(
                    Some(HOST),
                    Some(row.region),
                    "CreateInstances",
                    create_body(row, name),
                )
                .await;
            wait_for_state(&emulator, name, "running").await;

            for (operation, logged) in GUI_SESSION_OPERATIONS {
                let case = format!("{} — {operation} on {name:?}", row.case);
                let (status, body) = emulator
                    .call_at(
                        Some(HOST),
                        Some(row.region),
                        operation,
                        json!({"resourceName": name}),
                    )
                    .await;
                assert_refused(&case, status, &body, name);
                assert!(
                    stored_session(&emulator, name).is_none(),
                    "case {case}: a refused call records no session, got {:?}",
                    stored_session(&emulator, name)
                );
                if let Some(logged) = *logged {
                    let types = logged_types(&emulator, row.region, name).await;
                    assert!(
                        !types.iter().any(|entry| entry.as_str() == logged),
                        "case {case}: a refused call logs nothing, got {types:?}"
                    );
                }
            }
        }
    }
}

/// RULE: the gate is about what the computer IS, not about what it is doing, so
/// it refuses a computer in every lifecycle state — one still coming up, one
/// serving, and one that has been stopped.
#[tokio::test]
async fn the_gate_holds_in_every_lifecycle_state_of_the_computer() {
    let emulator = Emulator::new();
    let row = &ROWS[0];

    // `pending` is caught straight after the create, before the clock owes the
    // computer its running state.
    let coming_up = format!("{}-gate-pending", row.name);
    emulator
        .ok_at(
            Some(HOST),
            Some(row.region),
            "CreateInstances",
            create_body(row, &coming_up),
        )
        .await;
    let (status, body) = emulator
        .call_at(
            Some(HOST),
            Some(row.region),
            "StartGUISession",
            json!({"resourceName": coming_up}),
        )
        .await;
    assert_refused("a computer still coming up", status, &body, &coming_up);

    let serving = format!("{}-gate-running", row.name);
    emulator
        .ok_at(
            Some(HOST),
            Some(row.region),
            "CreateInstances",
            create_body(row, &serving),
        )
        .await;
    wait_for_state(&emulator, &serving, "running").await;
    let (status, body) = emulator
        .call_at(
            Some(HOST),
            Some(row.region),
            "StartGUISession",
            json!({"resourceName": serving}),
        )
        .await;
    assert_refused("a computer that is serving", status, &body, &serving);

    // And once it has been stopped: the computer cannot host a session either
    // way, and the answer is the gate's, because the gate is about the computer
    // rather than its state.
    emulator
        .ok_at(
            Some(HOST),
            Some(row.region),
            "StopInstance",
            json!({"instanceName": serving}),
        )
        .await;
    wait_for_state(&emulator, &serving, "stopped").await;
    let (status, body) = emulator
        .call_at(
            Some(HOST),
            Some(row.region),
            "StartGUISession",
            json!({"resourceName": serving}),
        )
        .await;
    assert_refused("a computer that was stopped", status, &body, &serving);
}

/// RULE: the gate is about the computer the name RESOLVED to, so a name no
/// computer is stored under is still answered with this operation's invalid-input
/// refusal and its fixed not-found message rather than with the Research
/// refusal.
#[tokio::test]
async fn a_name_no_computer_answers_to_is_still_the_invalid_input_refusal() {
    let emulator = Emulator::new();

    for name in ["ab", "never-created", "Probe_7", "gate-0123456789"] {
        for (operation, _) in GUI_SESSION_OPERATIONS {
            let case = format!("{operation} on {name:?}");
            let (status, body) = emulator
                .call(operation, json!({"resourceName": name}))
                .await;
            assert_eq!(
                status, 400,
                "case {case}: expected HTTP 400, got {status} {body:?}"
            );
            assert_eq!(
                error_code(&body),
                "InvalidInputException",
                "case {case}: expected the wire error InvalidInputException, got {body:?}"
            );
            assert_eq!(
                body["code"].as_str(),
                Some("InvalidInputException"),
                "case {case}: expected the body code InvalidInputException, got {body:?}"
            );
            assert_eq!(
                body["message"].as_str(),
                Some(crate::gui_session_start::REQUESTED_RESOURCE_NOT_FOUND),
                "case {case}: expected the fixed not-found message, got {body:?}"
            );
        }
    }
}

/// RULE: the gate is the computer's stored category and nothing else, so the same
/// computer that was refused is served once it carries the category a Lightsail
/// for Research blueprint stamps — every GUI-session operation of it.
#[tokio::test]
async fn the_same_computer_is_served_once_it_is_a_research_resource() {
    let emulator = Emulator::new();
    let row = &ROWS[0];
    let name = format!("{}-gate-lifted", row.name);
    emulator
        .ok_at(
            Some(HOST),
            Some(row.region),
            "CreateInstances",
            create_body(row, &name),
        )
        .await;
    wait_for_state(&emulator, &name, "running").await;

    let (status, body) = emulator
        .call_at(
            Some(HOST),
            Some(row.region),
            "StartGUISession",
            json!({"resourceName": name}),
        )
        .await;
    assert_refused("before the category is recorded", status, &body, &name);

    // The create stamped the category of the catalog the computer's blueprint
    // comes out of, which for an instance blueprint is none at all.
    assert_eq!(
        lightsail_state::with_state(emulator.engine(), |store| store
            .instance(&name)
            .and_then(|instance| instance.app_category.clone()))
        .expect("the suite's engine is the shared in-memory one"),
        lightsail_state::blueprint_app_category(row.blueprint_id).map(str::to_string),
        "case the stamped category: expected the category of the blueprint's own catalog"
    );

    // The category `CreateInstances` stamps from a Lightsail for Research
    // blueprint, recorded here through the same public state API a handler reads:
    // this case is about the GATE lifting for a computer that carries it, which
    // is the same whichever instance blueprint the row created from. A computer
    // created from a published Research blueprint is
    // `research_virtual_computers.rs`.
    as_research_computer(&emulator, &name);
    assert!(
        lightsail_state::with_state(emulator.engine(), |store| store
            .instance(&name)
            .is_some_and(lightsail_state::StoredInstance::is_lightsail_for_research))
        .expect("the suite's engine is the shared in-memory one"),
        "case the recorded category: the computer must now be a Research resource"
    );

    let started = emulator
        .ok_at(
            Some(HOST),
            Some(row.region),
            "StartGUISession",
            json!({"resourceName": name}),
        )
        .await;
    assert_eq!(
        started["operations"]
            .as_array()
            .map(|entries| entries.len()),
        Some(1),
        "case the served start: the call acts on one computer, so it logs one operation, \
         got {started:?}"
    );
    assert!(
        stored_session(&emulator, &name).is_some(),
        "case the served start: the session is recorded on the computer"
    );

    // And the sibling GUI-session operations are served for it too.
    let details = emulator
        .ok_at(
            Some(HOST),
            Some(row.region),
            "CreateGUISessionAccessDetails",
            json!({"resourceName": name}),
        )
        .await;
    assert_eq!(
        details["resourceName"].as_str(),
        Some(name.as_str()),
        "case the served read: expected the computer the request named, got {details:?}"
    );
    let stopped = emulator
        .ok_at(
            Some(HOST),
            Some(row.region),
            "StopGUISession",
            json!({"resourceName": name}),
        )
        .await;
    assert_eq!(
        stopped["operations"]
            .as_array()
            .map(|entries| entries.len()),
        Some(1),
        "case the served terminate: expected one log entry, got {stopped:?}"
    );
}
