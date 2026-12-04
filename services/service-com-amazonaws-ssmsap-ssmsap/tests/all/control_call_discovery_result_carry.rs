// SPDX-License-Identifier: CC0-1.0

//! What a control call that moves an application's own `Status` leaves it reporting about
//! its DISCOVERY — driven over the wire.
//!
//! RULE under test: a control call that moves an application's own `ApplicationStatus`
//! without re-running its discovery changes nothing about that discovery, so it carries
//! BOTH the discovery result the application is going to report and the sentence that
//! result explains itself with forward unchanged
//! (`Application$StatusMessage` is "the status message" of the status the application is
//! in — `smithy_query(query="doc", shape="Application", member="StatusMessage")` — and the
//! latest discovery result is what the application is explaining). Only a re-discovery
//! produces another result, and only one that could be carried out leaves nothing to
//! explain, which is what clears the sentence a failed one left behind.
//!
//! The rows span what the rule generalises over: which control call is made
//! (`StartApplication`, `StopApplication`, and a stop that also names the connected entity
//! to stop, so the switches of the same call are crossed with the rule), what the
//! application's latest discovery result is when the call is made (a re-discovery that
//! could be carried out, one that could not, and an application whose registration's own
//! discovery is the latest), and therefore whether there is a sentence to carry at all.
//! The second test spans the NUMBER of control calls chained onto one failed re-discovery,
//! and that a later successful one is what clears it.
//!
//! Every case goes through the real router with the owner of the application's Amazon EC2
//! instances mounted beside this service (the harness `tests/all/ec2_instance_shutdown.rs`
//! owns), so the restJson1 routing, the boundary constraint validation, the discovery hop
//! into EC2, the handler and the response serialization all run exactly as they do in the
//! emulator binary. Nothing reaches into `crate::state`: what a call left the application
//! reporting is only believed when `GetApplication` reports it back.
//!
//! Nothing here waits a fixed time: every outcome is a stored due instant nothing sleeps
//! for, so a case LOOKS AGAIN until the application reports it or [`SETTLE_DEADLINE`]
//! passes, and no assertion is made about elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ssmsap_ssmsap::ops::types::CONNECTED_ENTITY_TYPE_VALUES;
use service_com_amazonaws_ssmsap_ssmsap::state::{
    APPLICATION_STATUS_ACTIVATED, APPLICATION_STATUS_STOPPED, DISCOVERY_STATUS_REFRESH_FAILED,
    DISCOVERY_STATUS_REGISTERING, DISCOVERY_STATUS_SUCCESS, OPERATION_STATUS_INPROGRESS,
};

use crate::ec2_instance_shutdown::{registration, Emulator as WithEc2};
use crate::registration_outcome::{discovery_refusal, without_request_id};

/// How long a case is given for a change the clock owes an application, or a state EC2 owes
/// an instance.
///
/// Generous on purpose: the change is a stored due instant and nothing sleeps for one, so a
/// case looks again until it is reported. All this bound is for is that a change which
/// never comes fails instead of hanging; nothing asserts on elapsed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long one look-again cycle pauses before reading again. Not a bound on anything.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// What `GetApplication` reports of the status an application is in and the discovery
/// result it explains.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reported {
    /// `Application$Status`.
    status: String,
    /// `Application$DiscoveryStatus`.
    discovery_status: String,
    /// `Application$StatusMessage`, with an absent member read as the `None` it is.
    status_message: Option<String>,
}

/// What `GetApplication` reports for `id`.
async fn reported(emulator: &WithEc2, case: &str, id: &str) -> Reported {
    let reply = emulator
        .ssm_sap("/get-application", json!({"ApplicationId": id}))
        .await;
    let member = |name: &str| {
        reply
            .get("Application")
            .and_then(|application| application.get(name))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    Reported {
        status: member("Status").unwrap_or_else(|| {
            panic!("case {case:?}: expected an Application Status, got {reply}")
        }),
        discovery_status: member("DiscoveryStatus").unwrap_or_else(|| {
            panic!("case {case:?}: expected an Application DiscoveryStatus, got {reply}")
        }),
        status_message: member("StatusMessage"),
    }
}

/// The `Operation$Status` of the record `operation_id`.
async fn operation_status(emulator: &WithEc2, case: &str, operation_id: &str) -> String {
    let reply = emulator
        .ssm_sap("/get-operation", json!({"OperationId": operation_id}))
        .await;
    reply
        .get("Operation")
        .and_then(|operation| operation.get("Status"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected an Operation Status, got {reply}"))
        .to_string()
}

/// Wait until the discovery of `id` is no longer running, and answer what the application
/// reports then.
///
/// Polls the CONDITION: the next discovery result is due one span after the call that
/// started it whether or not anybody asks, so this looks again until it is reported.
async fn settled_discovery(emulator: &WithEc2, case: &str, id: &str) -> Reported {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let reported = reported(emulator, case, id).await;
        if reported.discovery_status != DISCOVERY_STATUS_REGISTERING {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the discovery of {id} must settle, it still reports {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Wait until EC2 reports `instance` in `want`.
async fn await_instance_state(emulator: &WithEc2, case: &str, instance: &str, want: &str) {
    let ids = [instance.to_string()];
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let states = emulator.instance_states(&ids).await;
        if states.get(instance).map(String::as_str) == Some(want) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: EC2 must report {instance} {want}, it reports {states:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Register `id` on `instance` and wait until its registration has settled as discovered —
/// the state a control call of this suite acts on.
async fn register_discovered(emulator: &WithEc2, case: &str, id: &str, instance: &str) {
    emulator
        .ssm_sap("/register-application", registration(id, instance, &[]))
        .await;
    let settled = settled_discovery(emulator, case, id).await;
    assert_eq!(
        (settled.status.as_str(), settled.discovery_status.as_str()),
        (APPLICATION_STATUS_ACTIVATED, DISCOVERY_STATUS_SUCCESS),
        "case {case:?}: setup expected a discovered application, got {settled:?}"
    );
}

/// Ask for a re-discovery of `id` and answer what it settled as.
async fn refresh(emulator: &WithEc2, case: &str, id: &str) -> Reported {
    emulator
        .ssm_sap("/start-application-refresh", json!({"ApplicationId": id}))
        .await;
    settled_discovery(emulator, case, id).await
}

/// A control call that moves an application's own `ApplicationStatus` without re-running
/// its discovery.
#[derive(Debug, Clone, Copy)]
enum Control {
    /// `StartApplication`.
    Start,
    /// `StopApplication`, carrying neither switch.
    Stop,
    /// `StopApplication` naming the connected entity to stop with the application, so the
    /// same call is made with its switch set.
    StopWithConnectedEntity,
}

impl Control {
    /// The path the call is made at, as the model binds it.
    fn path(self) -> &'static str {
        match self {
            Self::Start => "/start-application",
            Self::Stop | Self::StopWithConnectedEntity => "/stop-application",
        }
    }

    /// The request body: the application it names, plus the switch this variant carries.
    fn body(self, id: &str) -> Value {
        let mut body = json!({"ApplicationId": id});
        if matches!(self, Self::StopWithConnectedEntity) {
            // Read off the crate's own catalogue of the model's `ConnectedEntityType`
            // (`smithy_query(query="shape", shape="ConnectedEntityType")`) rather than
            // spelled a second time here.
            body["StopConnectedEntity"] = json!(CONNECTED_ENTITY_TYPE_VALUES[0]);
        }
        body
    }

    /// The `ApplicationStatus` the application settles in once this call's work is done.
    fn settled_status(self) -> &'static str {
        match self {
            Self::Start => APPLICATION_STATUS_ACTIVATED,
            Self::Stop | Self::StopWithConnectedEntity => APPLICATION_STATUS_STOPPED,
        }
    }
}

/// Make `control` against `id` and answer what the application reports once the work it
/// filed is done — the application in the status the call settles it in and the record it
/// filed out of `INPROGRESS`.
async fn settled_control(emulator: &WithEc2, case: &str, id: &str, control: Control) -> Reported {
    let reply = emulator.ssm_sap(control.path(), control.body(id)).await;
    let operation_id = reply
        .get("OperationId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected an OperationId, got {reply}"))
        .to_string();

    let want = control.settled_status();
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let operation = operation_status(emulator, case, &operation_id).await;
        let reported = reported(emulator, case, id).await;
        if operation != OPERATION_STATUS_INPROGRESS && reported.status == want {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {id} in {want} with its record settled, it reports \
             {reported:?} and {operation}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What the application's latest discovery result is when the control call is made.
#[derive(Debug, Clone, Copy)]
enum Latest {
    /// The registration's own discovery: nothing has re-run it.
    Registration,
    /// A re-discovery the owner of the instance let this service carry out.
    RediscoveryCarriedOut,
    /// A re-discovery it could not, so the application has a sentence to explain that
    /// result with.
    RediscoveryRefused,
}

/// One control call, and what the application's latest discovery result is when it is made.
#[derive(Debug)]
struct Row {
    case: &'static str,
    /// The `ApplicationId` the row registers, spanning the forms the modelled
    /// `^[\w\d\.-]+$` admits.
    id: &'static str,
    latest: Latest,
    control: Control,
    /// The `ApplicationDiscoveryStatus` the application reports before the control call —
    /// and, because that call re-runs no discovery, after it too.
    discovery_status: &'static str,
    /// Whether that discovery result has a sentence explaining it.
    explained: bool,
}

/// The rows: each control call crossed with the latest discovery result it carries.
const ROWS: &[Row] = &[
    Row {
        case: "a start after a re-discovery that could not be carried out",
        id: "carry-start-failed",
        latest: Latest::RediscoveryRefused,
        control: Control::Start,
        discovery_status: DISCOVERY_STATUS_REFRESH_FAILED,
        explained: true,
    },
    Row {
        case: "a stop after a re-discovery that could not be carried out",
        id: "carry.stop-failed",
        latest: Latest::RediscoveryRefused,
        control: Control::Stop,
        discovery_status: DISCOVERY_STATUS_REFRESH_FAILED,
        explained: true,
    },
    Row {
        case: "a stop of the connected entity too, after a re-discovery that could not be \
               carried out",
        id: "CARRY_STOP_DBMS_FAILED",
        latest: Latest::RediscoveryRefused,
        control: Control::StopWithConnectedEntity,
        discovery_status: DISCOVERY_STATUS_REFRESH_FAILED,
        explained: true,
    },
    Row {
        case: "a start after a re-discovery that was carried out",
        id: "c",
        latest: Latest::RediscoveryCarriedOut,
        control: Control::Start,
        discovery_status: DISCOVERY_STATUS_SUCCESS,
        explained: false,
    },
    Row {
        case: "a stop after a re-discovery that was carried out",
        id: "carry-stop-success",
        latest: Latest::RediscoveryCarriedOut,
        control: Control::Stop,
        discovery_status: DISCOVERY_STATUS_SUCCESS,
        explained: false,
    },
    Row {
        case: "a start of an application nothing has re-discovered",
        id: "carry-start-registered",
        latest: Latest::Registration,
        control: Control::Start,
        discovery_status: DISCOVERY_STATUS_SUCCESS,
        explained: false,
    },
];

/// RULE: a control call that moves the application's own status re-runs no discovery, so it
/// leaves the application reporting exactly the discovery result it reported before AND the
/// same sentence explaining it — whichever call it is and whatever that result was.
#[tokio::test]
async fn a_status_move_carries_the_discovery_result_and_its_explanation_forward() {
    for row in ROWS {
        let case = row.case;
        let emulator = WithEc2::new();
        let instance = emulator.launch_running(1).await[0].clone();
        register_discovered(&emulator, case, row.id, &instance).await;

        match row.latest {
            Latest::Registration => {}
            Latest::RediscoveryCarriedOut => {
                let refreshed = refresh(&emulator, case, row.id).await;
                assert_eq!(
                    (
                        refreshed.discovery_status.as_str(),
                        refreshed.status_message.as_ref()
                    ),
                    (DISCOVERY_STATUS_SUCCESS, None),
                    "case {case:?}: setup expected a re-discovery that was carried out, got \
                     {refreshed:?}"
                );
            }
            Latest::RediscoveryRefused => {
                // The owner of the instance is what decides whether this service's
                // discovery document can be run on it, so the re-discovery is made to fail
                // through EC2 itself.
                emulator
                    .ec2()
                    .stop_instances()
                    .instance_ids(&instance)
                    .send()
                    .await
                    .unwrap_or_else(|error| {
                        panic!("case {case:?}: EC2 must stop {instance}: {error:?}")
                    });
                await_instance_state(&emulator, case, &instance, "stopped").await;
                let refreshed = refresh(&emulator, case, row.id).await;
                assert_eq!(
                    refreshed.discovery_status, DISCOVERY_STATUS_REFRESH_FAILED,
                    "case {case:?}: setup expected a refused re-discovery, got {refreshed:?}"
                );
            }
        }

        let before = reported(&emulator, case, row.id).await;
        assert_eq!(
            before.discovery_status, row.discovery_status,
            "case {case:?}: expected the latest discovery result {}, got {before:?}",
            row.discovery_status
        );
        assert_eq!(
            before.status_message.is_some(),
            row.explained,
            "case {case:?}: a refused re-discovery explains itself and nothing else does, \
             got {before:?}"
        );
        if row.explained {
            let explanation = before
                .status_message
                .as_deref()
                .expect("checked present just above");
            assert_eq!(
                without_request_id(case, explanation),
                discovery_refusal(&instance),
                "case {case:?}: expected the refusal the re-discovery ran into, got \
                 {explanation:?}"
            );
        }

        let after = settled_control(&emulator, case, row.id, row.control).await;
        assert_eq!(
            after.status,
            row.control.settled_status(),
            "case {case:?}: expected the application in {}, got {after:?}",
            row.control.settled_status()
        );
        // The pair the call carried forward: the discovery result it reported before, and
        // the very sentence explaining that result.
        assert_eq!(
            after.discovery_status, before.discovery_status,
            "case {case:?}: expected the discovery result {} carried forward, got {after:?}",
            before.discovery_status
        );
        assert_eq!(
            after.status_message, before.status_message,
            "case {case:?}: expected the explanation {:?} carried forward, got {:?}",
            before.status_message, after.status_message
        );
    }
}

/// RULE: only a RE-DISCOVERY changes what the application reports about its discovery, so
/// however many status moves are chained onto a failed one the sentence stays, and the next
/// re-discovery that can be carried out is what clears it.
#[tokio::test]
async fn only_a_rediscovery_clears_the_sentence_a_failed_one_left() {
    let case = "control calls chained onto a failed re-discovery";
    let id = "carry-chain";
    let emulator = WithEc2::new();
    let instance = emulator.launch_running(1).await[0].clone();
    register_discovered(&emulator, case, id, &instance).await;

    emulator
        .ec2()
        .stop_instances()
        .instance_ids(&instance)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: EC2 must stop {instance}: {error:?}"));
    await_instance_state(&emulator, case, &instance, "stopped").await;
    let failed = refresh(&emulator, case, id).await;
    assert_eq!(
        failed.discovery_status, DISCOVERY_STATUS_REFRESH_FAILED,
        "case {case:?}: a re-discovery over a stopped instance fails, got {failed:?}"
    );
    let explanation = failed
        .status_message
        .clone()
        .unwrap_or_else(|| panic!("case {case:?}: a failed re-discovery explains itself"));
    assert_eq!(
        without_request_id(case, &explanation),
        discovery_refusal(&instance),
        "case {case:?}: expected the refusal the re-discovery ran into, got {explanation:?}"
    );

    // One, two and three status moves chained onto that result: each of them carries the
    // pair, so the count of calls made changes nothing.
    for (ordinal, control) in [Control::Start, Control::Stop, Control::Start]
        .into_iter()
        .enumerate()
    {
        let chained = settled_control(&emulator, case, id, control).await;
        assert_eq!(
            (
                chained.discovery_status.as_str(),
                chained.status_message.as_deref()
            ),
            (
                DISCOVERY_STATUS_REFRESH_FAILED,
                Some(explanation.as_str())
            ),
            "case {case:?}: after {} status move(s) expected the failed result and its \
             explanation, got {chained:?}",
            ordinal + 1
        );
    }

    // The instance can take a document again: the re-discovery is what produces another
    // result, and a result that explains itself is what clears the sentence.
    emulator
        .ec2()
        .start_instances()
        .instance_ids(&instance)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: EC2 must start {instance}: {error:?}"));
    await_instance_state(&emulator, case, &instance, "running").await;
    let recovered = refresh(&emulator, case, id).await;
    assert_eq!(
        (
            recovered.discovery_status.as_str(),
            recovered.status_message.as_ref()
        ),
        (DISCOVERY_STATUS_SUCCESS, None),
        "case {case:?}: the re-discovery succeeds and explains nothing, got {recovered:?}"
    );

    // And a status move after it carries THAT pair forward just the same.
    let after = settled_control(&emulator, case, id, Control::Start).await;
    assert_eq!(
        (after.discovery_status.as_str(), after.status_message.as_ref()),
        (DISCOVERY_STATUS_SUCCESS, None),
        "case {case:?}: a start carries the successful result forward, got {after:?}"
    );
}
