// SPDX-License-Identifier: CC0-1.0

//! WHY a gateway has settled by the time its creator comes back to it — and why no client can
//! postpone, or hurry, the instant it settles at.
//!
//! RULE: the instant a gateway's clock-owed transition comes due belongs to the CLOCK alone.
//! It is written by the call that arms the transition and by nothing else: a client that reads
//! the gateway, lists gateways, or is refused by it — the refusal of a mutation of the gateway
//! itself and of one of its targets alike — leaves that instant exactly where the arming call
//! put it, and a client that never looks at the gateway at all still finds it settled once the
//! instant passes.
//!
//! That is what makes the window a SCHEDULE rather than a count of a caller's visits, and it
//! is why the window's SIZE is what decides whether a client's next visit is served: because
//! looking neither shortens nor extends the wait, the span the service arms has to be over by
//! the time a client that went off to do other work comes back to the gateway — which is the
//! bound every armed window is held to in `tests/all/gateway_transient_window.rs`.
//!
//! The harness (the router, the wire helpers, the stored-record reader and the held due
//! instant) is the one that suite already owns; this file adds the rows that pin the
//! ownership of the instant, read back off the service's own stored record, so nothing here
//! depends on how fast this host dispatches a call.

use serde_json::Value;

use crate::gateway_transient_window::{
    create_gateway, gateway_body, gateway_record, get_gateway, hold_transient, router, send, text,
    update_body,
};

/// A `targetId` inside `TargetId`'s published pattern `^[0-9a-zA-Z]{10}$` that nothing mints.
const ABSENT_TARGET_ID: &str = "Zz99QqAa00";

/// One call a client makes while the gateway's transition is still owed.
struct Call {
    /// The operation asked for, which every assertion of the row names.
    case: &'static str,
    method: &'static str,
    /// Its path, where `{gateway}` stands for the created gateway's own path and `{target}`
    /// for a target id nothing minted.
    uri: &'static str,
    /// Whether the call carries an `UpdateGateway` body.
    updates: bool,
    /// The HTTP status it answers while the transition is owed.
    answers: u16,
}

/// The kinds of call a client makes before the transition it is waiting for comes due: the
/// reads that report the gateway, and the mutations the gateway's own status refuses — the
/// change to its own configuration and the removal of one of its targets, both the modelled
/// HTTP 400.
///
/// The gateway's own DELETION is not among them: it is the last transition of the gateway's
/// lifecycle, so it is served from the transient status and arms a due instant of its own
/// (`tests/all/gateway_delete_is_served_from_every_status.rs`), which is exactly what the
/// rows here must not do.
fn calls() -> [Call; 5] {
    [
        Call {
            case: "GetGateway",
            method: "GET",
            uri: "{gateway}",
            updates: false,
            answers: 200,
        },
        Call {
            case: "GetGateway again",
            method: "GET",
            uri: "{gateway}",
            updates: false,
            answers: 200,
        },
        Call {
            case: "ListGateways",
            method: "GET",
            uri: "/gateways/",
            updates: false,
            answers: 200,
        },
        Call {
            case: "a refused UpdateGateway",
            method: "PUT",
            uri: "{gateway}",
            updates: true,
            answers: 400,
        },
        Call {
            case: "a refused DeleteGatewayTarget",
            method: "DELETE",
            uri: "{gateway}targets/{target}/",
            updates: false,
            answers: 400,
        },
    ]
}

/// RULE: nothing a caller does moves the instant the clock owes the gateway its transition at
/// — not a read, not a second read, not a listing, and not a refusal it provoked.
///
/// Each row is answered through the wire, then the STORED due instant is read back and must be
/// the one the create armed, and the gateway must still report the status that instant
/// implies. The instant is held well into the future through the service's own field, so each
/// row meets the transient status because of the schedule and not because it outran a span.
#[tokio::test]
async fn nothing_a_caller_does_moves_the_due_instant_the_clock_owes() {
    let (router, engine) = router();
    let (status, created) =
        create_gateway(&router, &gateway_body("dueinstant", "AWS_IAM", None)).await;
    assert_eq!(
        status, 202,
        "setup: CreateGateway must be accepted, got {status} ({created})"
    );
    let id = text(&created, "gatewayId");

    hold_transient(&engine, &id);
    let armed = gateway_record(&engine, &id).settles_at;

    for call in calls() {
        let uri = call
            .uri
            .replace("{gateway}", &format!("/gateways/{id}/"))
            .replace("{target}", ABSENT_TARGET_ID);
        let body: Option<Value> = call.updates.then(|| update_body("dueinstant"));
        let (status, answered) = send(&router, call.method, &uri, body.as_ref()).await;
        assert_eq!(
            status, call.answers,
            "case {:?}: the call must answer {} while the transition is still owed, got \
             {status} ({answered})",
            call.case, call.answers
        );
        assert_eq!(
            gateway_record(&engine, &id).settles_at,
            armed,
            "case {:?}: the due instant is the clock's, so the call must not move it; it was \
             armed at {armed:?}",
            call.case
        );
        let (status, read) = get_gateway(&router, &id).await;
        assert_eq!(
            (status, text(&read, "status").as_str()),
            (200, "CREATING"),
            "case {:?}: the gateway still reports the status its unchanged due instant implies, \
             got {status} {} ({read})",
            call.case,
            text(&read, "status")
        );
    }
}
