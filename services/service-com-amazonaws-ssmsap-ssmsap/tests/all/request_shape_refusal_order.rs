// SPDX-License-Identifier: CC0-1.0

//! The ORDER in which a handler of this service states its two kinds of refusal.
//!
//! RULE under test: a refusal about what the request CARRIES — a bound or a catalogue the
//! handler re-states for an input member — is answered before any refusal about the
//! resource the request NAMES or the state that resource is in, so a caller whose request
//! is unusable is told to fix the request whatever the store holds, and the member-level
//! refusal an operation owns is reachable for every request that breaks it.
//!
//! Every case goes through the real router (the harness `tests/all/application_lifecycle.rs`
//! owns), so the restJson1 routing, the boundary constraint walk, the handler and the
//! response serialization all run exactly as they do in the emulator binary; the ONE
//! re-check the boundary walk refuses first (a catalogue over an enum member) is driven
//! through the handler itself, the way `tests/all/persisted_enum_handler_recheck.rs` drives
//! the same class of check.
//!
//! The rows span what the rule generalises over: the STATE of the resource the request
//! names (no such application, one still registering, one with a control call in flight,
//! one settled and idle, one deregistered), the request-shape refusal's own class (a
//! re-stated list bound, a catalogue over a list's entries, a catalogue over a filter name,
//! a conditional-requirement refusal), how far past the bound the request is, and WHICH
//! operation answers it (`StartConfigurationChecks`, three filtered listings and
//! `UpdateApplicationSettings`) — including the two sibling listings whose own resource
//! refusal carries a different status, so the ordering is observable and not only a
//! difference of wording.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ssmsap_ssmsap::ops::start_configuration_checks::{
    StartConfigurationChecks, StartConfigurationChecksErrorModeled,
};
use service_com_amazonaws_ssmsap_ssmsap::ops::types::{
    StartConfigurationChecksInput, CONFIGURATION_CHECK_TYPE_VALUES,
};
use service_com_amazonaws_ssmsap_ssmsap::scaffolded::Scaffolded;
use service_com_amazonaws_ssmsap_ssmsap::state::{
    APPLICATION_STATUS_ACTIVATED, CONFIGURATION_CHECK_FILTER_NAMES,
    MAX_CONFIGURATION_CHECKS_PER_REQUEST, MISSING_SETTINGS_MESSAGE, OPERATION_EVENT_FILTER_NAMES,
    OPERATION_FILTER_NAMES,
};
use smithy_server_runtime::{Operation, OperationError};

use crate::application_lifecycle::{valid_registration, Emulator, Reply};
use crate::persisted_enum_catalogues::expected_refusal;
use crate::validation_message_rendering::{message, VALIDATION_EXCEPTION};

/// The modelled error code an `ApplicationId` naming no registered application is refused
/// with where the operation models one (`smithy_query(query="operation",
/// operation="StartConfigurationChecks")`: `ResourceNotFoundException` `@httpError 404`).
const RESOURCE_NOT_FOUND_EXCEPTION: &str = "ResourceNotFoundException";

/// How long a poll for a state the clock owes may go on before the test fails. Generous by
/// design: the loop waits for the CONDITION, so only a store that never settles runs it out.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll loop pauses between looks.
const POLL_PAUSE: Duration = Duration::from_millis(50);

/// A `ListMode` the model's `ConfigurationCheckOperationListingMode` declares, so the
/// listing row's only failing member is its filter (`smithy_query(query="shape",
/// shape="ConfigurationCheckOperationListingMode")`: `ALL_OPERATIONS` |
/// `LATEST_PER_CHECK`).
const ALL_OPERATIONS: &str = "ALL_OPERATIONS";

/// A well-formed `OperationId` (the model's `OperationId` pattern) this emulator never
/// issued, so the listing that names it resolves to no record.
const UNISSUED_OPERATION_ID: &str = "00000000-0000-0000-0000-000000000000";

/// A `Filter$Name` no listing of this service reports, inside `FilterName`'s modelled
/// length so the boundary walk passes it to the handler.
const UNKNOWN_FILTER_NAME: &str = "NotAFilterName";

/// The one `FilterOperator` every filtered listing of this service offers, so a filter row
/// is refused for its NAME rather than for its operator (`smithy_query(query="shape",
/// shape="FilterOperator")`).
const EQUALS: &str = "Equals";

/// How this service states that `ConfigurationCheckIds` carries more entries than one
/// request may name.
///
/// Spelled out here rather than taken from the handler, so the sentence is pinned
/// independently of the one place the crate builds it — the ceiling itself is read from the
/// crate, so raising it does not make this row pass for the wrong reason.
fn over_long_list_refusal(count: usize) -> String {
    format!(
        "ConfigurationCheckIds holds at most {MAX_CONFIGURATION_CHECKS_PER_REQUEST} entries, \
         but {count} were given"
    )
}

/// How this service states that a listing cannot filter by the name a request carries.
fn unknown_filter_name_refusal(allowed_names: &[&str]) -> String {
    expected_refusal("Filter Name", allowed_names, UNKNOWN_FILTER_NAME)
}

/// `count` `ConfigurationCheckIds` entries, every one a value the model's
/// `ConfigurationCheckType` declares (read off the crate's catalogue constant, so a check
/// added to the model is spanned too), cycling the catalogue when more entries are wanted
/// than it holds — so the boundary walk passes the list through and the only thing that can
/// refuse it is the handler's own ceiling.
fn legal_checks(count: usize) -> Vec<String> {
    (0..count)
        .map(|index| {
            CONFIGURATION_CHECK_TYPE_VALUES[index % CONFIGURATION_CHECK_TYPE_VALUES.len()]
                .to_string()
        })
        .collect()
}

/// A `StartConfigurationChecks` body naming `application_id` and `count` legal checks.
fn start_checks_body(application_id: &str, count: usize) -> Value {
    json!({
        "ApplicationId": application_id,
        "ConfigurationCheckIds": legal_checks(count),
    })
}

/// `GetApplication` for `application_id`, over the wire.
async fn application(emulator: &Emulator, application_id: &str) -> Reply {
    emulator
        .send("/get-application", json!({"ApplicationId": application_id}))
        .await
}

/// Register `application_id` and look at `GetApplication` until the registration has
/// settled `ACTIVATED`, so the row's call is made against an application that is up.
///
/// The emulator never sleeps: a change the clock owes is materialised by the first request
/// at or after its due instant, so this looks AGAIN rather than waiting a fixed time.
async fn register_and_settle(emulator: &Emulator, application_id: &str) {
    let registered = emulator
        .send(
            "/register-application",
            valid_registration(application_id, "HANA"),
        )
        .await;
    assert_eq!(
        registered.status, 200,
        "setup {application_id:?}: expected 200 from RegisterApplication, got {registered:?}"
    );
    let started_at = Instant::now();
    loop {
        let reply = application(emulator, application_id).await;
        if reply.status == 200 && reply.app_str("Status") == APPLICATION_STATUS_ACTIVATED {
            return;
        }
        assert!(
            started_at.elapsed() < POLL_DEADLINE,
            "setup {application_id:?}: expected Status {APPLICATION_STATUS_ACTIVATED}, got \
             {reply:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The state the application a row names is in when the row's call is made.
#[derive(Debug, Clone, Copy)]
enum Named {
    /// Nothing was ever registered under the id, so resolving it answers the operation's
    /// not-found refusal.
    Absent,
    /// A registration still running, which `StartConfigurationChecks` refuses as a
    /// precondition the application has not met.
    Registering,
    /// A settled application with a control call still in flight, which every control call
    /// of this service refuses as work already under way.
    ControlInFlight,
    /// A settled application that owes nothing: the side of the rule where the resource
    /// refusals are silent.
    Idle,
    /// An application whose deregistration has completed, so the id names nothing again.
    Deregistered,
}

/// The id the row drives, with the store put in this state.
async fn named_application(emulator: &Emulator, state: Named, id: &str) -> String {
    match state {
        Named::Absent => id.to_string(),
        Named::Registering => {
            let registered = emulator
                .send("/register-application", valid_registration(id, "HANA"))
                .await;
            assert_eq!(
                registered.status, 200,
                "setup {id:?}: expected 200 from RegisterApplication, got {registered:?}"
            );
            id.to_string()
        }
        Named::ControlInFlight => {
            register_and_settle(emulator, id).await;
            let started = emulator
                .send("/start-application", json!({"ApplicationId": id}))
                .await;
            assert_eq!(
                started.status, 200,
                "setup {id:?}: expected 200 from StartApplication, got {started:?}"
            );
            id.to_string()
        }
        Named::Idle => {
            register_and_settle(emulator, id).await;
            id.to_string()
        }
        Named::Deregistered => {
            register_and_settle(emulator, id).await;
            let dropped = emulator
                .send("/deregister-application", json!({"ApplicationId": id}))
                .await;
            assert_eq!(
                dropped.status, 200,
                "setup {id:?}: expected 200 from DeregisterApplication, got {dropped:?}"
            );
            let started_at = Instant::now();
            loop {
                let reply = application(emulator, id).await;
                if reply.status != 200 {
                    return id.to_string();
                }
                assert!(
                    started_at.elapsed() < POLL_DEADLINE,
                    "setup {id:?}: expected the deregistration to remove the application, got \
                     {reply:?}"
                );
                tokio::time::sleep(POLL_PAUSE).await;
            }
        }
    }
}

/// Assert `reply` is the modelled request-shape refusal — HTTP 400 `ValidationException`
/// stating `expected` — and that it reports no started run.
fn assert_refused_for_the_request(case: &str, reply: &Reply, expected: &str) {
    assert_eq!(
        (reply.status, reply.code()),
        (400, VALIDATION_EXCEPTION),
        "case {case:?}: expected 400 {VALIDATION_EXCEPTION}, got {reply:?}"
    );
    let actual = message(reply);
    assert_eq!(
        actual, expected,
        "case {case:?}: expected {expected:?}, got {actual:?}"
    );
    assert!(
        reply.member("ConfigurationCheckOperations").is_none(),
        "case {case:?}: a refusal files no run, got {reply:?}"
    );
}

/// RULE: the re-stated `ConfigurationCheckIds` ceiling is answered whatever the application
/// the request names is — absent, still registering, busy with a control call, idle or
/// deregistered — so the 400 the member owns is reachable for every request that breaks it
/// instead of being hidden behind the 404 or the 409 the store happens to warrant.
#[tokio::test]
async fn an_over_long_check_list_is_refused_whatever_the_named_application_is() {
    let emulator = Emulator::new();

    // (label, the state the named application is in)
    let states = [
        ("no application of that id", Named::Absent),
        ("a registration still running", Named::Registering),
        ("a start still in flight", Named::ControlInFlight),
        ("a settled, idle application", Named::Idle),
        ("a completed deregistration", Named::Deregistered),
    ];

    for (index, (label, state)) in states.into_iter().enumerate() {
        let application_id =
            named_application(&emulator, state, &format!("order-{index}")).await;

        // How far past the ceiling the request is: one entry over, a few over, and twice
        // the ceiling.
        for count in [
            MAX_CONFIGURATION_CHECKS_PER_REQUEST + 1,
            MAX_CONFIGURATION_CHECKS_PER_REQUEST + 7,
            MAX_CONFIGURATION_CHECKS_PER_REQUEST * 2,
        ] {
            let case = format!("{label} with {count} checks");
            let reply = emulator
                .send(
                    "/start-configuration-checks",
                    start_checks_body(&application_id, count),
                )
                .await;
            assert_refused_for_the_request(&case, &reply, &over_long_list_refusal(count));
        }
    }

    // Nothing any of those refusals carried reached the store: the idle application, the
    // one row whose own reads are served, has no configuration check operation filed.
    let runs = emulator
        .send(
            "/list-configuration-check-operations",
            json!({"ApplicationId": "order-3", "ListMode": ALL_OPERATIONS}),
        )
        .await;
    assert_eq!(
        runs.status, 200,
        "expected 200 from ListConfigurationCheckOperations, got {runs:?}"
    );
    assert_eq!(
        runs.member("ConfigurationCheckOperations")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or_default(),
        0,
        "a refused start files no run, got {runs:?}"
    );
}

/// RULE, the other side: a list the ceiling admits is NOT refused for it, so putting the
/// bound first swallows no resource refusal and shifts no boundary — the resource refusals
/// still answer at the ceiling, one under it, and for a request naming no check at all,
/// and the same request against a registered application is served.
#[tokio::test]
async fn a_list_within_the_ceiling_still_meets_the_resource_refusal() {
    let emulator = Emulator::new();

    // (label, the body's `ConfigurationCheckIds`) — at the ceiling, well under it, one
    // entry, and the member omitted altogether.
    let bodies: Vec<(String, Value)> = vec![
        (
            format!("{MAX_CONFIGURATION_CHECKS_PER_REQUEST} checks, exactly the ceiling"),
            json!(legal_checks(MAX_CONFIGURATION_CHECKS_PER_REQUEST)),
        ),
        (
            "two checks".to_string(),
            json!(legal_checks(2)),
        ),
        ("one check".to_string(), json!(legal_checks(1))),
        ("no checks named at all".to_string(), Value::Null),
    ];

    // One settled application per row: a started run is IN PROGRESS until the clock brings
    // it due, and a check already running is refused for that — a conflict about the store
    // rather than about the list, which is not what these rows are about.
    let served_ids: Vec<String> = (0..bodies.len())
        .map(|index| format!("within-bound-{index}"))
        .collect();
    for application_id in &served_ids {
        register_and_settle(&emulator, application_id).await;
    }

    for ((label, checks), served_id) in bodies.into_iter().zip(&served_ids) {
        let mut body = json!({"ApplicationId": "no-such-application"});
        if !checks.is_null() {
            body["ConfigurationCheckIds"] = checks.clone();
        }
        let absent = emulator.send("/start-configuration-checks", body).await;
        assert_eq!(
            (absent.status, absent.code()),
            (404, RESOURCE_NOT_FOUND_EXCEPTION),
            "case {label:?}: expected 404 {RESOURCE_NOT_FOUND_EXCEPTION} for an application \
             that does not exist, got {absent:?}"
        );
        assert_eq!(
            message(&absent),
            "Application no-such-application doesn't exist.",
            "case {label:?}: expected the not-found wording, got {:?}",
            message(&absent)
        );

        let mut served_body = json!({"ApplicationId": served_id});
        if !checks.is_null() {
            served_body["ConfigurationCheckIds"] = checks;
        }
        let served = emulator
            .send("/start-configuration-checks", served_body)
            .await;
        assert_eq!(
            served.status, 200,
            "case {label:?}: expected a list within the ceiling to be served, got {served:?}"
        );
        assert!(
            served
                .member("ConfigurationCheckOperations")
                .and_then(Value::as_array)
                .is_some_and(|started| !started.is_empty()),
            "case {label:?}: a served start reports the runs it filed, got {served:?}"
        );
    }
}

/// RULE, for the re-check the boundary walk refuses first: the catalogue
/// `ConfigurationCheckIds` entries are re-stated against is also answered before the
/// application is resolved, so a request carrying an undefined check id is refused for that
/// id and not for an application id that names nothing.
///
/// Driven through the handler, because an enum member is walked by the boundary validator
/// the model generates and a request over the wire can never reach the handler's own
/// re-check (`tests/all/persisted_enum_handler_recheck.rs` says the same).
#[tokio::test]
async fn an_off_catalogue_check_is_refused_before_the_application_is_resolved() {
    // Nothing is registered at all, so every resolution of an `ApplicationId` here fails.
    let emulator = Emulator::new();
    let operation = StartConfigurationChecks::new(emulator.engine());
    let ctx = emulator.context();
    let legal = CONFIGURATION_CHECK_TYPE_VALUES[0].to_string();

    // The arrangements of a bad entry among good ones: alone, after a legal one, and
    // between two legal ones — plus a list that is BOTH over the ceiling and off the
    // catalogue, where the ceiling is the first thing stated.
    let rows: Vec<(&str, Vec<String>, String)> = vec![
        (
            "one undefined check, the only entry",
            vec!["SAP_CHECK_NOT_A_REAL_ID".to_string()],
            expected_refusal(
                "ConfigurationCheckIds",
                CONFIGURATION_CHECK_TYPE_VALUES,
                "SAP_CHECK_NOT_A_REAL_ID",
            ),
        ),
        (
            "an undefined check after a legal one",
            vec![legal.clone(), "NOT_A_CHECK".to_string()],
            expected_refusal(
                "ConfigurationCheckIds",
                CONFIGURATION_CHECK_TYPE_VALUES,
                "NOT_A_CHECK",
            ),
        ),
        (
            "an undefined check between two legal ones",
            vec![legal.clone(), "nope".to_string(), legal.clone()],
            expected_refusal("ConfigurationCheckIds", CONFIGURATION_CHECK_TYPE_VALUES, "nope"),
        ),
        (
            "over the ceiling AND off the catalogue",
            {
                let mut checks = legal_checks(MAX_CONFIGURATION_CHECKS_PER_REQUEST + 1);
                checks.push("NOT_A_CHECK".to_string());
                checks
            },
            over_long_list_refusal(MAX_CONFIGURATION_CHECKS_PER_REQUEST + 2),
        ),
    ];

    for (case, checks, expected) in rows {
        let answered = operation
            .handle(
                StartConfigurationChecksInput {
                    application_id: "no-such-application".to_string(),
                    configuration_check_ids: Some(checks),
                },
                &ctx,
            )
            .await;
        let error = match answered {
            Err(error) => error,
            Ok(output) => panic!(
                "case {case:?}: expected the request to be refused for what it carries, got \
                 {output:?}"
            ),
        };
        assert_eq!(
            (error.http_status(), error.shape_name()),
            (400, VALIDATION_EXCEPTION),
            "case {case:?}: expected 400 {VALIDATION_EXCEPTION}, got {error:?}"
        );
        let stated = match &error {
            Scaffolded::Modeled(StartConfigurationChecksErrorModeled::ValidationException(
                refusal,
            )) => refusal.message.clone().unwrap_or_default(),
            other => panic!("case {case:?}: expected a ValidationException, got {other:?}"),
        };
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// RULE, across the operations it holds for: every handler of this crate that re-states a
/// constraint on what the request CARRIES answers that refusal before the resource the
/// request names is resolved — the two listings whose own resource refusal is a 404 making
/// the order observable as a status, and the other two as the sentence they state.
#[tokio::test]
async fn every_request_shape_refusal_precedes_the_resource_refusal() {
    // Nothing is registered and no record was ever filed, so every resource a row names
    // resolves to nothing.
    let emulator = Emulator::new();
    let bad_filter = json!([{"Name": UNKNOWN_FILTER_NAME, "Operator": EQUALS, "Value": "x"}]);

    // (label, path, body, the sentence the refusal must state)
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "StartConfigurationChecks over its check-list ceiling",
            "/start-configuration-checks",
            start_checks_body(
                "no-such-application",
                MAX_CONFIGURATION_CHECKS_PER_REQUEST + 1,
            ),
            over_long_list_refusal(MAX_CONFIGURATION_CHECKS_PER_REQUEST + 1),
        ),
        (
            "ListOperations with a filter name it does not report",
            "/list-operations",
            json!({"ApplicationId": "no-such-application", "Filters": bad_filter}),
            unknown_filter_name_refusal(OPERATION_FILTER_NAMES),
        ),
        (
            "ListConfigurationCheckOperations with a filter name it does not report",
            "/list-configuration-check-operations",
            json!({
                "ApplicationId": "no-such-application",
                "ListMode": ALL_OPERATIONS,
                "Filters": bad_filter,
            }),
            unknown_filter_name_refusal(CONFIGURATION_CHECK_FILTER_NAMES),
        ),
        (
            "ListOperationEvents with a filter name it does not report",
            "/list-operation-events",
            json!({"OperationId": UNISSUED_OPERATION_ID, "Filters": bad_filter}),
            unknown_filter_name_refusal(OPERATION_EVENT_FILTER_NAMES),
        ),
        (
            "UpdateApplicationSettings naming no setting to change",
            "/update-application-settings",
            json!({"ApplicationId": "no-such-application"}),
            MISSING_SETTINGS_MESSAGE.to_string(),
        ),
    ];

    for (case, path, body, expected) in rows {
        let reply = emulator.send(path, body).await;
        assert_refused_for_the_request(case, &reply, &expected);
    }
}
