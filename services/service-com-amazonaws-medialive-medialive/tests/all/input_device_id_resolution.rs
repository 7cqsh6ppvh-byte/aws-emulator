// SPDX-License-Identifier: CC0-1.0

//! How every MediaLive operation that addresses a Link device by its
//! `InputDeviceId` answers an id it cannot resolve to a device of this account.
//!
//! The refusal is a property of the ID rather than of the operation that names
//! it: the same id is refused the same way whether it is read, configured,
//! commanded or transferred, and whether the request asks for the device or for
//! its thumbnail sub-resource. So the table below is the CROSS PRODUCT of the
//! eleven operations that carry an `InputDeviceId` and a set of ids nothing
//! claimed, and one claimed device is the control: the same calls on it are not
//! refused for their id.
//!
//! Every test drives the service the way a client does — through
//! `MultiServiceRouter::dispatch` with real HTTP requests — so what is asserted
//! is the emulator's wire behaviour, not an internal function's return value.
//!
//! The wire harness (`medialive`, `call`, `call_raw`, `error_code`,
//! `error_message`) and the claim helper are the crate's shared ones — reused,
//! not copied.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::input_device_maintenance_window::claim_device;
use crate::wire::{call, call_raw, error_code, error_message, medialive, DEFAULT_REGION};

/// The status an unresolvable `InputDeviceId` earns: "unprocessable entity", the
/// `@httpError` of `com.amazonaws.medialive#UnprocessableEntityException`
/// (`smithy_query(query="shape", shape="UnprocessableEntityException")`).
const UNPROCESSABLE: u16 = 422;

/// The error class that status carries, as a client reads it off the wire.
const UNPROCESSABLE_ENTITY: &str = "UnprocessableEntityException";

/// The whole message such a refusal carries: fixed text, naming neither the id
/// the request sent nor the operation that refused it.
const INVALID_ID: &str = "invalid id";

/// One operation that addresses a device by its `InputDeviceId`, as a client
/// calls it.
struct Addressing {
    /// The operation's name, for the case label.
    op: &'static str,
    /// Its HTTP method and the path under `/prod/inputDevices/{InputDeviceId}`
    /// its binding adds (`smithy_query(query="operation", operation="<op>")`).
    method: &'static str,
    suffix: &'static str,
    /// The request body a client sends, for the two operations whose input
    /// carries members beside the id.
    body: fn() -> Option<Value>,
    /// What the SAME call answers on a device this account HAS claimed: the
    /// operation's success, or — for the three transfer resolutions, which need
    /// a transfer pending on the device — the modelled `ConflictException` (409)
    /// that says the device has none. Either way it is not a refusal of the id,
    /// which is what makes the 422 above about the id.
    on_a_claimed_device: u16,
}

/// No body: the operations whose only input member is the path id.
fn no_body() -> Option<Value> {
    None
}

/// The eleven operations an `InputDeviceId` reaches this service through
/// (`smithy_query(query="digest")`, the operations whose input carries the
/// `InputDeviceId` `@httpLabel`).
fn addressings() -> Vec<Addressing> {
    vec![
        Addressing {
            op: "DescribeInputDevice",
            method: "GET",
            suffix: "",
            body: no_body,
            on_a_claimed_device: 200,
        },
        Addressing {
            op: "DescribeInputDeviceThumbnail",
            method: "GET",
            suffix: "/thumbnailData",
            body: no_body,
            on_a_claimed_device: 200,
        },
        Addressing {
            op: "UpdateInputDevice",
            method: "PUT",
            suffix: "",
            body: || Some(json!({ "name": "refusal-probe" })),
            on_a_claimed_device: 200,
        },
        Addressing {
            op: "StartInputDevice",
            method: "POST",
            suffix: "/start",
            body: no_body,
            on_a_claimed_device: 200,
        },
        Addressing {
            op: "StopInputDevice",
            method: "POST",
            suffix: "/stop",
            body: no_body,
            on_a_claimed_device: 200,
        },
        Addressing {
            op: "RebootInputDevice",
            method: "POST",
            suffix: "/reboot",
            body: no_body,
            on_a_claimed_device: 200,
        },
        Addressing {
            op: "StartInputDeviceMaintenanceWindow",
            method: "POST",
            suffix: "/startInputDeviceMaintenanceWindow",
            body: no_body,
            on_a_claimed_device: 200,
        },
        Addressing {
            op: "TransferInputDevice",
            method: "POST",
            suffix: "/transfer",
            // "The AWS account ID (12 digits) for the recipient of the device
            // transfer."
            body: || Some(json!({ "targetCustomerId": "111122223333" })),
            on_a_claimed_device: 200,
        },
        Addressing {
            op: "AcceptInputDeviceTransfer",
            method: "POST",
            suffix: "/accept",
            body: no_body,
            on_a_claimed_device: 409,
        },
        Addressing {
            op: "CancelInputDeviceTransfer",
            method: "POST",
            suffix: "/cancel",
            body: no_body,
            on_a_claimed_device: 409,
        },
        Addressing {
            op: "RejectInputDeviceTransfer",
            method: "POST",
            suffix: "/reject",
            body: no_body,
            on_a_claimed_device: 409,
        },
    ]
}

/// Issue one of those calls against `id` and read back its status and its JSON
/// body.
///
/// The thumbnail read is the one operation with a required `Accept` header
/// ("Indicates the requested type for the thumbnail"), so it is sent the way a
/// client sends it — through the harness's raw call, whose body is the image on
/// a success and the error envelope on a refusal.
async fn address(
    router: &MultiServiceRouter,
    addressing: &Addressing,
    id: &str,
) -> (u16, Value) {
    let uri = format!("/prod/inputDevices/{id}{}", addressing.suffix);
    if addressing.suffix == "/thumbnailData" {
        let (status, bytes, _headers) = call_raw(
            router,
            DEFAULT_REGION,
            addressing.method,
            &uri,
            (addressing.body)(),
            &[("accept", "image/jpeg")],
        )
        .await;
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        return (status, body);
    }
    call(router, addressing.method, &uri, (addressing.body)()).await
}

/// The id of the one device the control store holds.
const CLAIMED: &str = "hd-claimed000001";

/// The ids nothing claims, each differing from the rest along what the rule
/// generalises over: which `InputDeviceType` prefix the id carries, how long and
/// in which character class its unit identifier is, how near it comes to the id
/// of the device that DOES exist, and whether it is of the documented device-id
/// form at all ("The unique ID of this input device. For example,
/// hd-123456789abcdef").
fn unresolvable_ids() -> Vec<(&'static str, &'static str)> {
    vec![
        ("the hd id the member documents by example", "hd-123456789abcdef"),
        ("a uhd id", "uhd-0a1b2c3d4e5f6071"),
        ("a short unit identifier", "hd-0f1e2d3c"),
        (
            "a 32-character unit identifier",
            "uhd-00112233445566778899aabbccddeeff",
        ),
        ("a prefix of the claimed id", "hd-claimed00000"),
        ("the claimed id with one character more", "hd-claimed0000012"),
        // A device id is the unit's own identifier rather than a name this
        // service assigns, so it is matched as the claim spelled it.
        ("the claimed id in another case", "HD-Claimed000001"),
        ("an id of neither Link form", "not-a-device"),
        ("a prefix with no unit identifier", "hd-"),
    ]
}

/// Rule: an operation that addresses a Link device by its `InputDeviceId`
/// refuses an id it cannot resolve to a device of this account as one the
/// service will not process — HTTP 422 `UnprocessableEntityException` carrying
/// the fixed message "invalid id" — and reports no device.
///
/// The table is every such operation against every id above, because the class
/// of the refusal is a property of the id and not of the operation, of the id's
/// shape, or of whether the store holds other devices.
#[tokio::test]
async fn an_unresolvable_input_device_id_is_unprocessable() {
    let router = medialive();
    // A device DOES exist, so the refusals below are about the id the request
    // sent and not about an empty store.
    claim_device(&router, "the control device", CLAIMED).await;
    let empty = medialive();

    for addressing in addressings() {
        for (shape, id) in unresolvable_ids() {
            for (store, holding) in [
                (&router, "a store holding another device"),
                (&empty, "an empty store"),
            ] {
                let case = format!("{}/{shape}/{holding}", addressing.op);
                let (status, body) = address(store, &addressing, id).await;
                assert_eq!(
                    status, UNPROCESSABLE,
                    "case {case:?}: expected {UNPROCESSABLE} for {id:?}, got {status}: {body}"
                );
                assert_eq!(
                    error_code(status, &body),
                    UNPROCESSABLE_ENTITY,
                    "case {case:?}: expected {UNPROCESSABLE_ENTITY} for {id:?}, got {body}"
                );
                assert_eq!(
                    error_message(&body),
                    INVALID_ID,
                    "case {case:?}: expected the fixed message {INVALID_ID:?}, got {:?}",
                    error_message(&body)
                );
                // The refusal says nothing about the id it was given and
                // reports no device.
                for member in ["id", "arn", "type", "validationErrors"] {
                    assert!(
                        body.get(member).is_none(),
                        "case {case:?}: expected the refusal to carry no {member}, got {body}"
                    );
                }
                assert!(
                    !error_message(&body).contains(id),
                    "case {case:?}: expected the message not to repeat the id, got {:?}",
                    error_message(&body)
                );
            }
        }
    }
}

/// Rule, the other side of it: an id the service CAN resolve is not refused —
/// the same eleven calls on a device this account claimed answer that
/// operation's own outcome, so the 422 above is about the id and not about the
/// operation.
#[tokio::test]
async fn the_same_calls_on_a_claimed_device_are_not_refused_for_their_id() {
    for addressing in addressings() {
        // One store per operation: the commands write the device, and what this
        // suite is about is how each of them answers a resolvable id.
        let router = medialive();
        claim_device(&router, addressing.op, CLAIMED).await;

        let (status, body) = address(&router, &addressing, CLAIMED).await;
        assert_eq!(
            status, addressing.on_a_claimed_device,
            "case {:?}: expected {} on a claimed device, got {status}: {body}",
            addressing.op, addressing.on_a_claimed_device
        );
        assert_ne!(
            error_code(status, &body),
            UNPROCESSABLE_ENTITY,
            "case {:?}: expected a resolvable id not to be refused, got {body}",
            addressing.op
        );
    }
}

/// Rule: a refused request changes nothing — a refusal of the id leaves the
/// devices the account does hold exactly as they were, so the store a later
/// caller reads is the one the refused calls never reached.
#[tokio::test]
async fn refusing_the_id_leaves_the_stored_devices_alone() {
    let router = medialive();
    claim_device(&router, "the control device", CLAIMED).await;

    let (status, before) = call(&router, "GET", "/prod/inputDevices", None).await;
    assert_eq!(
        status, 200,
        "setup: ListInputDevices: expected 200, got {status}: {before}"
    );

    for addressing in addressings() {
        for (_shape, id) in unresolvable_ids() {
            let (status, body) = address(&router, &addressing, id).await;
            assert_eq!(
                status, UNPROCESSABLE,
                "case {:?}/{id:?}: expected {UNPROCESSABLE}, got {status}: {body}",
                addressing.op
            );
        }
    }

    let (status, after) = call(&router, "GET", "/prod/inputDevices", None).await;
    assert_eq!(
        status, 200,
        "ListInputDevices after the refusals: expected 200, got {status}: {after}"
    );
    assert_eq!(
        after, before,
        "expected the refused calls to leave the listing alone, got {after}"
    );
}
