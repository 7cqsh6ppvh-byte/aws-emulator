// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal a Lightsail operation answers a request naming a resource it
//! cannot find with, driven over the wire through the same front door a client
//! uses: `POST /` with `X-Amz-Target: Lightsail_20161128.<Operation>` and an
//! `awsJson1_1` body, dispatched by the multi-service router, so the
//! modelled-constraint walk, the handler and the awsJson error envelope are all
//! exercised rather than bypassed.
//!
//! The rule under test: Lightsail has no single missing-resource refusal — the
//! error SHAPE, the body `code` and the message are the refusing operation's own,
//! and both shapes are modelled on each of these operations, so which one is
//! served is observable. Three classes are pinned here:
//!
//! * the GUI-session calls (`StartGUISession`, `StopGUISession`,
//!   `CreateGUISessionAccessDetails`) refuse an unresolvable `resourceName` with
//!   the modelled `InvalidInputException`, the exception's own name in `code`, and
//!   a message that is entirely fixed text — it names no identifier, no resource
//!   type and no id;
//! * `GetContainerServiceMetricData` refuses an unresolvable `serviceName` with
//!   that same exception, and its message is built from the request: fixed text
//!   around the identifier it carried, quoted;
//! * the resource readers keep the service's `DoesNotExist` envelope
//!   (`NotFoundException` over HTTP 400, `code` `DoesNotExist`, "The
//!   &lt;ResourceType&gt; does not exist: &lt;name&gt;") for exactly the same
//!   condition — the control that makes the first two a per-operation fact rather
//!   than a service-wide one.
//!
//! So each case is a TABLE: one row per operation, crossed with identifiers
//! differing in length, case, digits and separators, plus the created-then-deleted
//! path where the resource DID exist and the refusal must read the same as for one
//! never created. The HTTP harness is the one `instance_lifecycle.rs` already has.

use serde_json::{json, Value};

use crate::instance_lifecycle::{does_not_exist_message, error_code, Emulator};

/// The wire error (awsJson `__type`) of the refusal these operations answer, and
/// the body `code` the GUI-session calls carry with it: the modelled exception's
/// own name in both.
///
/// `pub(crate)` so a sibling suite about this refusal class names it once here
/// rather than carrying a copy.
pub(crate) const INVALID_INPUT: &str = "InvalidInputException";

/// The wire error of the OTHER class — the envelope the resource readers answer
/// the same condition with — and the body `code` it carries.
const NOT_FOUND: &str = "NotFoundException";
/// See [`NOT_FOUND`].
const DOES_NOT_EXIST: &str = "DoesNotExist";

/// The whole message a GUI-session call refuses an unresolvable resource with.
///
/// SOURCE: the recorded refusals of `StartGUISession`, `StopGUISession` and
/// `CreateGUISessionAccessDetails` naming a resource the account does not hold.
/// Every character is fixed text; the recorded run's own resource name is not
/// part of it, which is the point of the "discloses nothing" assertion below.
const REQUESTED_RESOURCE_NOT_FOUND: &str = "Requested resource not found.";

/// The message the container-service metric read refuses an unresolvable service
/// with: fixed text around the identifier the request carried, quoted with double
/// quotes.
///
/// SOURCE: the recorded refusal of a `GetContainerServiceMetricData` naming a
/// container service the account does not hold.
fn missing_service_message(name: &str) -> String {
    format!(r#"Resource with name "{name}" does not exist."#)
}

/// Identifiers nothing is created under, differing along what the rule
/// generalises over: the length, the case, the digits and the separators. Every
/// one satisfies the modelled `ResourceName` pattern `^\w[\w\-]*\w$`, so the
/// centralized walk passes it through to the handler.
const MISSING_NAMES: &[&str] = &[
    "ab",
    "never-created",
    "Probe_7",
    "a-name-with-many-hyphen-separated-words-and-digits-0123456789",
];

/// Identifiers the modelled `ResourceName` pattern `^\w[\w\-]*\w$` does NOT admit:
/// a leading and trailing separator, a single character, a dotted name, one
/// carrying a space and one carrying a slash.
///
/// A name of this form names no virtual computer either, and the GUI-session calls
/// report exactly that rather than a constraint rejection — which is why
/// `resourceName` carries `skip_validation` on their input shapes. The recorded
/// `-bad-name-` is one row of this class, not the class.
const MALFORMED_NAMES: &[&str] = &["-bad-name-", "x", "dotted.name", "two words", "a/b"];

/// The same for the modelled `ContainerServiceName`, whose pattern
/// `^[a-z0-9]{1,2}|[a-z0-9][a-z0-9-]+[a-z0-9]$` admits neither upper case nor
/// underscores: the shortest form, a hyphenated name, and one carrying digits.
const MISSING_SERVICES: &[&str] = &["cs", "never-created-service", "svc-0123456789"];

/// The GUI-session operations, each addressing one virtual computer by
/// `resourceName`.
///
/// SOURCE: `smithy_query(query="operation",operation="StartGUISession,\
/// StopGUISession,CreateGUISessionAccessDetails")` — one `@required`
/// `resourceName` each, and both `InvalidInputException` and `NotFoundException`
/// modelled on all three.
///
/// `pub(crate)` so a sibling suite spanning the same three operations takes this
/// one list rather than repeating it.
pub(crate) const GUI_SESSION_OPERATIONS: &[&str] = &[
    "StartGUISession",
    "StopGUISession",
    "CreateGUISessionAccessDetails",
];

/// The blueprint, bundle and zone the created-then-deleted computer uses.
const BLUEPRINT: &str = "amazon_linux_2023";
const BUNDLE: &str = "micro_3_0";
const ZONE: &str = "us-east-1a";

/// A `GetContainerServiceMetricData` body naming `service`, well formed in every
/// other respect so the only thing its refusal can be about is the name.
fn container_metric_body(service: &str) -> Value {
    json!({
        "serviceName": service,
        "metricName": "CPUUtilization",
        "period": 300,
        "startTime": 1_760_000_000_i64,
        "endTime": 1_760_003_600_i64,
        "statistics": ["Average"],
    })
}

/// Assert `status`/`body` is the fixed-text invalid-input refusal, and that it
/// discloses nothing of `name`.
///
/// `pub(crate)` so every suite about this refusal class asserts it through the
/// one helper.
pub(crate) fn assert_fixed_text_refusal(case: &str, status: u16, body: &Value, name: &str) {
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
        Some(REQUESTED_RESOURCE_NOT_FOUND),
        "case {case}: expected the fixed message {REQUESTED_RESOURCE_NOT_FOUND:?}, got {body:?}"
    );
    assert!(
        !body["message"]
            .as_str()
            .is_some_and(|message| message.contains(name)),
        "case {case}: the message is fixed text, so it must not carry the identifier, got \
         {body:?}"
    );
}

// ---------------------------------------------------------------------------
// The GUI-session class
// ---------------------------------------------------------------------------

/// RULE: a GUI-session call naming a resource the account does not hold is
/// refused with the modelled `InvalidInputException` and the service's fixed
/// not-found sentence, whichever of the three operations it is and whatever the
/// identifier looked like.
#[tokio::test]
async fn a_gui_session_call_on_an_unresolvable_name_is_refused_as_invalid_input() {
    let emulator = Emulator::new();

    for operation in GUI_SESSION_OPERATIONS {
        for name in MISSING_NAMES {
            let case = format!("{operation} on {name:?}");
            let (status, body) = emulator
                .call(operation, json!({"resourceName": name}))
                .await;
            assert_fixed_text_refusal(&case, status, &body, name);
        }
    }
}

/// RULE: the refusal is about the RESOLUTION, so a name the modelled
/// `ResourceName` pattern does not even admit earns the same refusal as a
/// well-formed name nothing was created under: it names no virtual computer, and
/// that is what these operations report — never the boundary walk's constraint
/// rejection.
#[tokio::test]
async fn a_malformed_name_earns_the_same_refusal_as_a_well_formed_missing_one() {
    let emulator = Emulator::new();

    for operation in GUI_SESSION_OPERATIONS {
        for name in MALFORMED_NAMES {
            let case = format!("{operation} on the malformed {name:?}");
            let (status, body) = emulator
                .call(operation, json!({"resourceName": name}))
                .await;
            assert_fixed_text_refusal(&case, status, &body, name);
        }
    }
}

/// RULE: the refusal is about the resolution and not about how the name came to
/// be unresolvable, so a computer that existed and was deleted earns exactly the
/// refusal a name nothing was ever created under does — while the resource reader
/// of the same name keeps its own envelope.
#[tokio::test]
async fn a_deleted_computer_earns_the_same_refusal_as_one_never_created() {
    let emulator = Emulator::new();
    let name = "gui-session-deleted-host";

    emulator
        .ok(
            "CreateInstances",
            json!({
                "instanceNames": [name],
                "availabilityZone": ZONE,
                "blueprintId": BLUEPRINT,
                "bundleId": BUNDLE,
            }),
        )
        .await;
    // The computer is really there before it is deleted, so the refusals below
    // are about the delete and not about an empty store.
    emulator
        .ok("GetInstance", json!({"instanceName": name}))
        .await;
    emulator
        .ok(
            "DeleteInstance",
            json!({"instanceName": name, "forceDeleteAddOns": true}),
        )
        .await;

    for operation in GUI_SESSION_OPERATIONS {
        let case = format!("{operation} on the deleted {name:?}");
        let (status, body) = emulator
            .call(operation, json!({"resourceName": name}))
            .await;
        assert_fixed_text_refusal(&case, status, &body, name);
    }

    // The CONTROL: the instance reader answers the same condition with the
    // service's `DoesNotExist` envelope, so the refusal above is this operation
    // class's own and not a change to how the service reports a missing resource.
    assert_instance_reader_does_not_exist(&format!("the deleted {name:?}"), &emulator, name).await;
}

/// Assert the instance READER answers the missing `name` with the service's
/// `DoesNotExist` envelope — the control that keeps the refusal above a fact
/// about the GUI-session operations rather than about the service.
///
/// `pub(crate)` so a sibling suite asserts the same control through this helper.
pub(crate) async fn assert_instance_reader_does_not_exist(
    case: &str,
    emulator: &Emulator,
    name: &str,
) {
    let (status, body) = emulator
        .call("GetInstance", json!({"instanceName": name}))
        .await;
    assert_eq!(
        status, 400,
        "case GetInstance on {case}: expected HTTP 400, got {status} {body:?}"
    );
    assert_eq!(
        error_code(&body),
        NOT_FOUND,
        "case GetInstance on {case}: expected the wire error {NOT_FOUND}, got {body:?}"
    );
    assert_eq!(
        body["code"].as_str(),
        Some(DOES_NOT_EXIST),
        "case GetInstance on {case}: expected the body code {DOES_NOT_EXIST}, got {body:?}"
    );
    assert_eq!(
        body["message"].as_str(),
        Some(does_not_exist_message("Instance", name).as_str()),
        "case GetInstance on {case}: expected the resource-type/name message, got {body:?}"
    );
}

// ---------------------------------------------------------------------------
// The container-service metric class
// ---------------------------------------------------------------------------

/// RULE: `GetContainerServiceMetricData` naming a container service the account
/// does not hold in the request's region is refused with the modelled
/// `InvalidInputException`, whose message is the service's fixed sentence around
/// the identifier the request carried, quoted.
#[tokio::test]
async fn a_container_metric_read_on_an_unresolvable_service_is_refused_as_invalid_input() {
    let emulator = Emulator::new();

    for service in MISSING_SERVICES {
        let case = format!("GetContainerServiceMetricData on {service:?}");
        let (status, body) = emulator
            .call("GetContainerServiceMetricData", container_metric_body(service))
            .await;
        assert_eq!(
            status, 400,
            "case {case}: expected HTTP 400, got {status} {body:?}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_INPUT,
            "case {case}: expected the wire error {INVALID_INPUT}, got {body:?}"
        );
        let want = missing_service_message(service);
        assert_eq!(
            body["message"].as_str(),
            Some(want.as_str()),
            "case {case}: expected the message {want:?}, got {body:?}"
        );

        // The CONTROL: the container service READER answers the same missing
        // service with the service's `DoesNotExist` envelope, so the refusal
        // above belongs to the metric read rather than to the kind of resource.
        let (status, read) = emulator
            .call("GetContainerServices", json!({"serviceName": service}))
            .await;
        assert_eq!(
            status, 400,
            "case GetContainerServices on {service:?}: expected HTTP 400, got {status} {read:?}"
        );
        assert_eq!(
            error_code(&read),
            NOT_FOUND,
            "case GetContainerServices on {service:?}: expected the wire error {NOT_FOUND}, got \
             {read:?}"
        );
        assert_eq!(
            read["message"].as_str(),
            Some(does_not_exist_message("ContainerService", service).as_str()),
            "case GetContainerServices on {service:?}: expected the resource-type/name message, \
             got {read:?}"
        );
    }
}
