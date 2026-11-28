// SPDX-License-Identifier: CC0-1.0

//! `Application$StatusMessage` is the application's own state, so EVERY response that
//! carries an `Application` reports the same one — driven over the wire.
//!
//! RULE under test: `Application$StatusMessage` is "the status message"
//! (`smithy_query(query="doc", shape="Application", member="StatusMessage")`) of the status
//! the application is IN, and it is read off the one application record, so the sentence it
//! carries does not depend on which response carries that `Application` or on which
//! reference the read resolved it by: the `RegisterApplication` response of a registration
//! whose work is still under way reports none, and once the clock has brought that work to
//! its outcome, `GetApplication` reports the refusal the work ran into — the sentence the
//! record of that work reports in `Operation$StatusMessage` — identically for
//! `ApplicationId`, `ApplicationArn` and `AppRegistryArn`, and nothing at all for an
//! outcome that explains itself.
//!
//! The rows span what the rule generalises over: both outcomes a registration's discovery
//! settles as (one the owner of the named instance let this service carry out and one it
//! could not, so one application has an explanation to report and the other has none),
//! crossed with each response that carries an `Application` and each of the three
//! references `GetApplication` resolves an application by
//! (`smithy_query(query="operation", operation="GetApplication")`).
//!
//! Every case goes through the real router with the owner of the Amazon EC2 instances
//! mounted beside this service (the harness `tests/all/ec2_instance_shutdown.rs` owns), so
//! the restJson1 routing, the discovery hop into EC2, the handler and the response
//! serialization all run as they do in the emulator binary; nothing reaches into
//! `crate::state`.
//!
//! Nothing here waits a fixed time: the outcome is a stored due instant nothing sleeps for,
//! so a case LOOKS AGAIN until it is reported or [`SETTLE_DEADLINE`] passes, and no
//! assertion is made about elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ssmsap_ssmsap::state::{
    APPLICATION_STATUS_ACTIVATED, APPLICATION_STATUS_FAILED, APPLICATION_STATUS_REGISTERING,
    DISCOVERY_STATUS_REGISTERING, DISCOVERY_STATUS_REGISTRATION_FAILED, DISCOVERY_STATUS_SUCCESS,
    OPERATION_STATUS_INPROGRESS,
};

use crate::ec2_instance_shutdown::{registration, Emulator as WithEc2, UNHELD_INSTANCE};

/// How long a case is given for an outcome the clock owes.
///
/// Generous on purpose: the outcome is a stored due instant and nothing sleeps for one, so a
/// case looks again until it is reported. All this bound is for is that an outcome which
/// never comes fails instead of hanging; nothing asserts on elapsed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long one look-again cycle pauses before reading again. Not a bound on anything.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// What a response's `Application` reports about the status it is in.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reported {
    status: String,
    discovery_status: String,
    /// `Application$StatusMessage`, treating a JSON `null` as the absent member it is.
    status_message: Option<String>,
    /// `Application$Arn` — one of the references `GetApplication` resolves by.
    arn: String,
    /// `Application$AppRegistryArn` — another of them.
    app_registry_arn: String,
}

/// Read the `Application` a response carries.
fn reported(case: &str, reply: &Value) -> Reported {
    let application = reply
        .get("Application")
        .unwrap_or_else(|| panic!("case {case:?}: expected an Application, got {reply}"));
    let member = |name: &str| {
        application
            .get(name)
            .filter(|value| !value.is_null())
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let required = |name: &str| {
        member(name)
            .unwrap_or_else(|| panic!("case {case:?}: expected an Application {name}, got {reply}"))
    };
    Reported {
        status: required("Status"),
        discovery_status: required("DiscoveryStatus"),
        status_message: member("StatusMessage"),
        arn: required("Arn"),
        app_registry_arn: required("AppRegistryArn"),
    }
}

/// Resolve the application by `reference` and read the `Application` the response carries.
async fn get_application(emulator: &WithEc2, case: &str, reference: Value) -> Reported {
    let reply = emulator.ssm_sap("/get-application", reference).await;
    reported(case, &reply)
}

/// Read the application by `ApplicationId` until it reports `status` — the outcome the clock
/// owes it — and answer what it reported then.
async fn read_when(emulator: &WithEc2, case: &str, id: &str, status: &str) -> Reported {
    let until = Instant::now() + SETTLE_DEADLINE;
    loop {
        let seen = get_application(emulator, case, json!({"ApplicationId": id})).await;
        if seen.status == status {
            return seen;
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: expected the application to reach {status}, it reports {seen:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `Operation$StatusMessage` the record `operation_id` reports once it has reached a
/// terminal status — the explanation of the very work the application's status came out of.
async fn record_explanation(emulator: &WithEc2, case: &str, operation_id: &str) -> Option<String> {
    let until = Instant::now() + SETTLE_DEADLINE;
    loop {
        let reply = emulator
            .ssm_sap("/get-operation", json!({"OperationId": operation_id}))
            .await;
        let operation = reply
            .get("Operation")
            .unwrap_or_else(|| panic!("case {case:?}: expected an Operation, got {reply}"));
        let status = operation
            .get("Status")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: expected an Operation Status, got {reply}"));
        if status != OPERATION_STATUS_INPROGRESS {
            return operation
                .get("StatusMessage")
                .filter(|value| !value.is_null())
                .and_then(Value::as_str)
                .map(str::to_string);
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: expected the record {operation_id} to settle, it reports {reply}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One registration, and the outcome the discovery it runs on the instance it names leaves
/// the application with.
#[derive(Debug)]
struct Row {
    case: &'static str,
    /// `None` is the instance this suite launches through EC2 itself, so the owner holds it
    /// and reports it running; `Some` is a value that owner resolves to no instance.
    instance: Option<&'static str>,
    /// The `ApplicationStatus` the registration settles as.
    status: &'static str,
    /// The `ApplicationDiscoveryStatus` it settles as.
    discovery_status: &'static str,
    /// Whether the settled application has to EXPLAIN that outcome.
    explains: bool,
}

/// The rows: both outcomes a registration's discovery settles as.
const ROWS: &[Row] = &[
    Row {
        case: "an instance the owner holds and reports running",
        instance: None,
        status: APPLICATION_STATUS_ACTIVATED,
        discovery_status: DISCOVERY_STATUS_SUCCESS,
        explains: false,
    },
    Row {
        case: "an id the owner holds no instance for",
        instance: Some(UNHELD_INSTANCE),
        status: APPLICATION_STATUS_FAILED,
        discovery_status: DISCOVERY_STATUS_REGISTRATION_FAILED,
        explains: true,
    },
];

/// RULE: the explanation of the status an application is in is that application's own state,
/// so the response of the call that filed the work reports none while the work runs, and
/// every reference the settled application is read back by reports the same one.
#[tokio::test]
async fn every_response_carrying_an_application_reports_the_same_explanation() {
    let emulator = WithEc2::new();
    let launched = emulator.launch_running(1).await[0].clone();

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let application_id = format!("explained-elsewhere-{index}");
        let instance = row.instance.unwrap_or(launched.as_str());

        // The response of the call that FILES the work: the registration is under way, so
        // whatever it is going to settle as, the application it answers with explains
        // nothing yet.
        let filed = emulator
            .ssm_sap(
                "/register-application",
                registration(&application_id, instance, &[]),
            )
            .await;
        let operation = filed
            .get("OperationId")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: expected an OperationId, got {filed}"))
            .to_string();
        let accepted = reported(case, &filed);
        assert_eq!(
            (
                accepted.status.as_str(),
                accepted.discovery_status.as_str(),
                accepted.status_message.as_ref()
            ),
            (
                APPLICATION_STATUS_REGISTERING,
                DISCOVERY_STATUS_REGISTERING,
                None
            ),
            "case {case:?}: a registration under way explains nothing, got {accepted:?}"
        );

        // The outcome the clock owes it, read by the reference the registration named.
        let settled = read_when(&emulator, case, &application_id, row.status).await;
        assert_eq!(
            settled.discovery_status, row.discovery_status,
            "case {case:?}: expected the discovery result {}, got {settled:?}",
            row.discovery_status
        );
        assert_eq!(
            settled.status_message.is_some(),
            row.explains,
            "case {case:?}: expected an explanation = {}, got {settled:?}",
            row.explains
        );

        // It is the sentence the record of THAT work reports, and it names the instance the
        // discovery was to be carried out on.
        let explanation = record_explanation(&emulator, case, &operation).await;
        assert_eq!(
            settled.status_message, explanation,
            "case {case:?}: expected the application to explain its status with the sentence \
             its own operation record reports ({explanation:?}), got {settled:?}"
        );
        if let Some(relayed) = &settled.status_message {
            assert!(
                relayed.contains(instance),
                "case {case:?}: expected the explanation to name {instance}, got {relayed:?}"
            );
        }

        // Every other reference resolves the same application record, so every one of them
        // reports that same explanation — and reporting it changes nothing a later caller
        // sees.
        let references = [
            ("ApplicationId", json!({"ApplicationId": &application_id})),
            ("ApplicationArn", json!({"ApplicationArn": &settled.arn})),
            (
                "AppRegistryArn",
                json!({"AppRegistryArn": &settled.app_registry_arn}),
            ),
        ];
        for (reference, body) in references {
            let again = get_application(&emulator, case, body).await;
            assert_eq!(
                again, settled,
                "case {case:?}: expected the application read by {reference} to report the \
                 same outcome as {settled:?}, got {again:?}"
            );
        }
    }
}
