// SPDX-License-Identifier: CC0-1.0

//! Every operation record this service retains is one an API caller can reach, driven over
//! the wire.
//!
//! Every case goes through the real router (the harness `tests/all/application_lifecycle.rs`
//! owns), so the restJson1 routing, the boundary constraint walk, the handler and the
//! response serialization all run exactly as they do in the emulator binary. The ONE read
//! of the store is the set of `OperationId`s the Region's partition holds a record under:
//! stating what is RETAINED is the only way to state that nothing unreachable was written,
//! and every expectation about a record itself is made over the wire through `GetOperation`
//! and `ListOperations`.
//!
//! RULE under test: an operation record exists only where an API caller can read it back —
//! through the `OperationId` the call that filed it reported to its caller
//! (`GetOperation`), or through the application-scoped listing of the registration it was
//! filed against (`ListOperations`) — so the records a Region holds are exactly the ones
//! some response handed an id out for, and a call whose modelled output carries no
//! `OperationId` and whose own work ends the registration such a listing would report the
//! record under files none.
//!
//! `DeregisterApplication` is the only call of this service that is both: its output models
//! no member at all (`smithy_query(query="operation", operation="DeregisterApplication")`),
//! and the registration ends at the instant the call is accepted, so `ListOperations` for
//! that id is refused from there on (`tests/all/deregistration_window.rs` pins that
//! refusal's own code and wording). Every other call that files a record reports the id of
//! the record it filed — one `OperationId`, or the `OperationIds` list
//! `UpdateApplicationSettings` reports — and the rows below span them.
//!
//! The rows differ along what the rule generalises over: which control calls were made
//! before the deregistration, how many records they filed, whether the call reports its id
//! as one member or as a list, and the form of the `ApplicationId`.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::application_lifecycle::{valid_registration, Emulator, Reply, REGION};
use crate::validation_message_rendering::VALIDATION_EXCEPTION;

/// `OperationStatus$INPROGRESS`, as the model spells it — the status a record carries
/// while the work it tracks is still running.
const INPROGRESS: &str = "INPROGRESS";

/// How long a poll for a status the clock owes may go on before the case fails. Generous
/// by design: the loop waits for the CONDITION, and only a store that never settles can
/// run it out.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long the poll loop pauses between looks.
const POLL_PAUSE: Duration = Duration::from_millis(50);

/// One call made on the application before it is deregistered, and the body it is made
/// with beyond the `ApplicationId` every one of them carries.
struct Call {
    /// The restJson1 path the model binds the operation to.
    path: &'static str,
    /// The members beyond `ApplicationId`, as a JSON object.
    extra: fn() -> Value,
}

/// No member beyond `ApplicationId`.
fn no_extra() -> Value {
    json!({})
}

/// A stop asked for with both of the switches `StopApplication` takes, so its record
/// carries `Properties` as well.
fn stop_switches() -> Value {
    json!({"StopConnectedEntity": "DBMS", "IncludeEc2InstanceShutdown": true})
}

/// A settings update that changes one credential — `UpdateApplicationSettings` needs a
/// setting to change, and it is the one call of this service that reports the id of the
/// record it filed as a LIST (`OperationIds`).
fn credential_update() -> Value {
    json!({
        "CredentialsToAddOrUpdate": [{
            "DatabaseName": "HDB",
            "CredentialType": "ADMIN",
            "SecretId": "sap/hdb/admin-rotated",
        }],
    })
}

const START: Call = Call {
    path: "/start-application",
    extra: no_extra,
};

const STOP: Call = Call {
    path: "/stop-application",
    extra: stop_switches,
};

const REFRESH: Call = Call {
    path: "/start-application-refresh",
    extra: no_extra,
};

const UPDATE_SETTINGS: Call = Call {
    path: "/update-application-settings",
    extra: credential_update,
};

/// One application, the calls made on it, and the deregistration that ends it.
struct Case {
    label: &'static str,
    /// The `ApplicationId`, spanning the forms the modelled `^[\w\d\.-]+$` admits.
    id: &'static str,
    /// An `ApplicationType` value (`smithy_query(query="shape",
    /// shape="ApplicationType")`: `HANA` | `SAP_ABAP`).
    app_type: &'static str,
    /// The control calls made on the registration, in order, each one waited out before
    /// the next is made.
    calls: &'static [Call],
}

/// The rows: from a registration whose id is handed out and nothing else, up to a
/// registration several control calls were made on, across both application types.
const CASES: &[Case] = &[
    Case {
        label: "a registration alone",
        id: "HDB",
        app_type: "HANA",
        calls: &[],
    },
    Case {
        label: "a registration and a start",
        id: "a",
        app_type: "HANA",
        calls: &[START],
    },
    Case {
        label: "a registration and a stop asked for with both switches",
        id: "HDB-TEST",
        app_type: "HANA",
        calls: &[STOP],
    },
    Case {
        label: "a registration and a settings update, whose id comes back in a list",
        id: "abap.prod_01",
        app_type: "HANA",
        calls: &[UPDATE_SETTINGS],
    },
    Case {
        label: "a registration and a refresh",
        id: "hdb.2",
        app_type: "SAP_ABAP",
        calls: &[REFRESH],
    },
    Case {
        label: "a registration, a start and a stop",
        id: "HDB_3",
        app_type: "HANA",
        calls: &[START, STOP],
    },
];

/// Every `OperationId` a reply handed its caller: the single `OperationId` member most of
/// these calls report, and the `OperationIds` list `UpdateApplicationSettings` reports.
fn reported_ids(reply: &Reply) -> Vec<String> {
    let single = reply
        .member("OperationId")
        .and_then(Value::as_str)
        .map(str::to_string);
    let listed = reply
        .member("OperationIds")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<String>>()
        })
        .unwrap_or_default();
    single.into_iter().chain(listed).collect()
}

/// The `Operation$Id` of every record a `ListOperations` page reported.
fn listed_ids(reply: &Reply) -> BTreeSet<String> {
    reply
        .member("Operations")
        .and_then(Value::as_array)
        .map(|records| {
            records
                .iter()
                .filter_map(|record| record.get("Id").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Register one HANA or SAP_ABAP application and return the `OperationId` its
/// registration reported.
async fn register(emulator: &Emulator, label: &str, id: &str, app_type: &str) -> String {
    let reply = emulator
        .send("/register-application", valid_registration(id, app_type))
        .await;
    assert_eq!(
        reply.status, 200,
        "case {label:?}: expected 200 from RegisterApplication, got {reply:?}"
    );
    let ids = reported_ids(&reply);
    assert_eq!(
        ids.len(),
        1,
        "case {label:?}: a registration reports the id of the record it filed, got {reply:?}"
    );
    ids[0].clone()
}

/// Make `call` on `id` and return the `OperationId`s its reply reported.
async fn control(emulator: &Emulator, label: &str, id: &str, call: &Call) -> Vec<String> {
    let mut body = (call.extra)();
    body.as_object_mut()
        .expect("the extra members are a JSON object")
        .insert("ApplicationId".to_string(), json!(id));
    let reply = emulator.send(call.path, body).await;
    assert_eq!(
        reply.status, 200,
        "case {label:?}: expected 200 from {}, got {reply:?}",
        call.path
    );
    let ids = reported_ids(&reply);
    assert!(
        !ids.is_empty(),
        "case {label:?}: {} must report the id of the record it filed, got {reply:?}",
        call.path
    );
    ids
}

/// The record `id` names, as `GetOperation` reports it.
async fn read_record(emulator: &Emulator, id: &str) -> Reply {
    emulator
        .send("/get-operation", json!({"OperationId": id}))
        .await
}

/// Look at `GetOperation` until the record `id` names has left `INPROGRESS`.
///
/// The clock is what ends the work a control call started, and a change it still owes an
/// application is what makes the next control call a conflict — so this looks AGAIN rather
/// than waiting a fixed time, and fails only if the record never settles.
async fn await_settled(emulator: &Emulator, label: &str, id: &str) {
    let started_at = Instant::now();
    loop {
        let reply = read_record(emulator, id).await;
        if reply.status == 200 && reply.op_str("Status") != INPROGRESS {
            return;
        }
        assert!(
            started_at.elapsed() < POLL_DEADLINE,
            "case {label:?}: expected the record {id:?} to leave {INPROGRESS}, got {reply:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// Every `OperationId` the [`REGION`] partition holds a record under.
fn retained_records(emulator: &Emulator) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    emulator.with_state(|state| {
        ids.extend(state.region(REGION).operations.keys().cloned());
    });
    ids
}

/// Whether the [`REGION`] partition still holds any registered application.
fn holds_an_application(emulator: &Emulator) -> bool {
    let mut held = false;
    emulator.with_state(|state| {
        held = !state.region(REGION).applications.is_empty();
    });
    held
}

#[tokio::test]
async fn every_retained_operation_record_is_one_a_caller_can_read_back() {
    for case in CASES {
        let label = case.label;
        let emulator = Emulator::new();

        // A second application nobody deregisters, so the row's assertions are about the
        // records of the registration the deregistration ends and not about the partition
        // being empty.
        let survivor = format!("{}-keep", case.id);
        let survivor_record = register(&emulator, label, &survivor, case.app_type).await;

        let mut mine: BTreeSet<String> = BTreeSet::new();
        let registration = register(&emulator, label, case.id, case.app_type).await;
        mine.insert(registration.clone());
        let mut latest = registration;
        for call in case.calls {
            // A change the clock still owes the application is an operation already under
            // way on it, which the next control call is refused for.
            await_settled(&emulator, label, &latest).await;
            let filed = control(&emulator, label, case.id, call).await;
            latest = filed
                .last()
                .expect("a control call reports at least one id")
                .clone();
            mine.extend(filed);
        }

        // Every record the responses handed an id out for is reachable BOTH ways while the
        // registration lives: by its own id, and in the listing of the application it was
        // filed against.
        for id in &mine {
            let reply = read_record(&emulator, id).await;
            assert_eq!(
                (reply.status, reply.op_str("ResourceId")),
                (200, case.id),
                "case {label:?}: the record {id:?} a response handed out must resolve for the \
                 application it was filed against, got {reply:?}"
            );
        }
        let listing = emulator
            .send("/list-operations", json!({"ApplicationId": case.id}))
            .await;
        assert_eq!(
            listing.status, 200,
            "case {label:?}: expected 200 from ListOperations, got {listing:?}"
        );
        assert_eq!(
            listed_ids(&listing),
            mine,
            "case {label:?}: expected the listing to report exactly the {} record(s) whose \
             ids were handed out ({mine:?}), got {listing:?}",
            mine.len()
        );

        let deregistered = emulator
            .send("/deregister-application", json!({"ApplicationId": case.id}))
            .await;
        assert_eq!(
            deregistered.status, 200,
            "case {label:?}: expected 200 from DeregisterApplication, got {deregistered:?}"
        );
        assert!(
            reported_ids(&deregistered).is_empty(),
            "case {label:?}: DeregisterApplicationOutput models no member, so the call hands \
             out no OperationId, got {deregistered:?}"
        );

        // Neither reader can reach a record of that deregistration: the listing is refused
        // for an id no registration answers for (the code and wording are pinned by
        // `tests/all/deregistration_window.rs`), and no id was handed out to resolve one
        // by. So the partition must hold no such record — what it holds is exactly the
        // ids the responses reported.
        let refused = emulator
            .send("/list-operations", json!({"ApplicationId": case.id}))
            .await;
        assert_eq!(
            (refused.status, refused.code()),
            (400, VALIDATION_EXCEPTION),
            "case {label:?}: a listing scoped to a deregistered id reports no records at all, \
             got {refused:?}"
        );
        let mut handed_out = mine.clone();
        handed_out.insert(survivor_record.clone());
        assert_eq!(
            retained_records(&emulator),
            handed_out,
            "case {label:?}: the Region must retain exactly the records whose ids were handed \
             out ({handed_out:?})"
        );

        // The history of calls already made is what survives, so each of those ids still
        // resolves after the registration they were filed against has ended.
        for id in &mine {
            let reply = read_record(&emulator, id).await;
            assert_eq!(
                (reply.status, reply.op_str("ResourceId")),
                (200, case.id),
                "case {label:?}: the record {id:?} is history the deregistration keeps, got \
                 {reply:?}"
            );
        }

        // With the other registration ended too the partition holds no application at all,
        // and still nothing beyond the records a caller can read back by id.
        let last = emulator
            .send("/deregister-application", json!({"ApplicationId": survivor}))
            .await;
        assert_eq!(
            last.status, 200,
            "case {label:?}: expected 200 from the second DeregisterApplication, got {last:?}"
        );
        assert!(
            !holds_an_application(&emulator),
            "case {label:?}: every registration of the Region has ended, so it holds none"
        );
        assert_eq!(
            retained_records(&emulator),
            handed_out,
            "case {label:?}: a Region whose registrations have all ended holds only the \
             records whose ids were handed out ({handed_out:?})"
        );
        for id in &handed_out {
            let reply = read_record(&emulator, id).await;
            assert_eq!(
                reply.status, 200,
                "case {label:?}: the record {id:?} must still resolve by the id handed out, \
                 got {reply:?}"
            );
        }
    }
}
