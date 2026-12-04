// SPDX-License-Identifier: CC0-1.0

//! `DeleteGateway` against a gateway in EVERY status a gateway can report.
//!
//! RULE: a gateway's deletion is the last transition of its lifecycle and supersedes whatever
//! transition the clock still owes it, so an authorized `DeleteGateway` on a gateway that
//! exists is ACCEPTED whatever status that gateway reports — `CREATING` and `UPDATING` while
//! a transition is still owed, the terminal `FAILED` and `UPDATE_UNSUCCESSFUL`, the settled
//! `READY`, and `DELETING` for the `@idempotent` repeat. The model gates the delete on
//! nothing but the gateway's existence (`smithy_query(query="operation",
//! operation="DeleteGateway")`: the input is `gatewayIdentifier` alone, the success is HTTP
//! 202 with `gatewayId` and `status`), and a status that withheld it would leave a gateway
//! that never settles undeletable.
//!
//! The one thing that does conflict with the deletion is a dependent the caller has to remove
//! first — a target still attached, pinned in `tests/all/gateway_dependent_children.rs`.
//!
//! It is the rule the rest of the family's deletes already follow: a rate limit's delete is
//! served whatever status the limit is in (`tests/all/gateway_rate_limit_deletion_in_any_status.rs`)
//! and a target's delete reads nothing of the target's own status either.
//!
//! Every row asks for the same thing: the delete answers 202 reporting the gateway's own id
//! and `DELETING`, the gateway reads back in `DELETING`, and once the removal the delete owes
//! the clock falls due every read of it is the modelled 404. The rows differ along the status
//! the gateway is in when the delete arrives — the whole of `GatewayStatus`
//! (`smithy_query(query="shape",shape="GatewayStatus")`) — which is what the rule generalises
//! over.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::state;

use crate::gateway_transient_window::{
    create_gateway, gateway_body, gateway_record, get_gateway, hold_transient, router, send, text,
    update_body,
};

/// This service's store, as the engine hands it out.
type Store = state::ComAmazonawsBedrockagentcorecontrolAmazonbedrockagentcorecontrolState;

/// How long a poll loop looks for a clock-owed change before giving up, and how long it pauses
/// between two looks. Generous: the loop finishes as soon as the change is due, and the
/// deadline only catches one that never comes.
const POLL_DEADLINE: Duration = Duration::from_secs(60);
const POLL_PAUSE: Duration = Duration::from_millis(5);

/// The whole sentence a read of a gateway that is not there answers with.
const GATEWAY_NOT_FOUND: &str = "Failed to retrieve gateway because it doesn't exist. Retry the \
                                 request with a different resource identifier.";

/// The error code `restJson1` puts in the body's `__type`.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// `DELETE /gateways/{gatewayIdentifier}/`.
async fn delete_gateway(
    router: &smithy_server_runtime::MultiServiceRouter,
    id: &str,
) -> (u16, Value) {
    send(router, "DELETE", &format!("/gateways/{id}/"), None).await
}

/// Put the gateway in a TERMINAL status no request of this service drives it into (`FAILED`,
/// `UPDATE_UNSUCCESSFUL`), by writing the two status fields the service itself stores and
/// leaving the due instant behind, so the status under test is the settled one.
fn force_terminal_status(engine: &Arc<engine::InMemoryEngine>, id: &str, status: &str) {
    let store = engine.state::<Store>();
    let mut store = store.lock();
    let gateway = store
        .gateways
        .get_mut(id)
        .unwrap_or_else(|| panic!("the store holds the gateway {id:?} this test created"));
    gateway.transient_status = status.to_string();
    gateway.settled_status = status.to_string();
    gateway.settles_at = SystemTime::now() - Duration::from_millis(1);
}

/// Read the gateway until it reports `wanted`: the transitions are the clock's, so the wait
/// looks for that CONDITION and not for a span to pass.
async fn await_status(
    router: &smithy_server_runtime::MultiServiceRouter,
    id: &str,
    wanted: &str,
    case: &str,
) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, body) = get_gateway(router, id).await;
        if text(&body, "status") == wanted {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the gateway must report {wanted} on the clock, last read {status} \
             ({body})"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// Read the gateway until it is gone, and answer that last read.
async fn await_gone(
    router: &smithy_server_runtime::MultiServiceRouter,
    id: &str,
    case: &str,
) -> (u16, Value) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let answer = get_gateway(router, id).await;
        if answer.0 == 404 {
            return answer;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the removal the delete owes must come due, last read {} ({})",
            answer.0,
            answer.1
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// How the gateway under test is brought into the status its row is about.
#[derive(Debug, Clone, Copy)]
enum Setup {
    /// The transient status the create itself leaves behind, held where the service's own due
    /// instant puts it.
    HeldCreate,
    /// Settled on the clock, by polling for the status the create owes.
    Settled,
    /// An update accepted on a settled gateway, its transient status held.
    HeldUpdate,
    /// A terminal status no operation drives, written into the stored record.
    Terminal,
    /// A deletion already accepted: the row is the `@idempotent` repeat.
    Deleted,
}

/// RULE: whatever status a gateway reports, the delete of it is accepted (202, `DELETING`) and
/// the clock then removes it.
#[tokio::test]
async fn a_delete_is_served_whatever_status_the_gateway_reports() {
    // (case, the status the gateway reports when the delete arrives, how it gets there).
    // The statuses are the whole of `GatewayStatus`:
    // `smithy_query(query="shape",shape="GatewayStatus")` declares CREATING, DELETING, FAILED,
    // READY, UPDATE_UNSUCCESSFUL and UPDATING.
    let rows: [(&str, &str, Setup); 6] = [
        ("CREATING: the create is still owed", "CREATING", Setup::HeldCreate),
        ("READY: settled on the clock", "READY", Setup::Settled),
        ("UPDATING: an update is still owed", "UPDATING", Setup::HeldUpdate),
        ("FAILED: a terminal status", "FAILED", Setup::Terminal),
        (
            "UPDATE_UNSUCCESSFUL: a terminal status",
            "UPDATE_UNSUCCESSFUL",
            Setup::Terminal,
        ),
        ("DELETING: the idempotent repeat", "DELETING", Setup::Deleted),
    ];

    for (index, (case, status_wanted, setup)) in rows.into_iter().enumerate() {
        let (router, engine) = router();
        let name = format!("delgw{index}");
        let (code, created) = create_gateway(&router, &gateway_body(&name, "AWS_IAM", None)).await;
        assert_eq!(
            code, 202,
            "case {case:?}: the gateway under test must be created, got {code} ({created})"
        );
        let id = text(&created, "gatewayId");

        match setup {
            Setup::HeldCreate => hold_transient(&engine, &id),
            Setup::Settled => await_status(&router, &id, "READY", case).await,
            Setup::HeldUpdate => {
                await_status(&router, &id, "READY", case).await;
                let (code, updated) =
                    send(&router, "PUT", &format!("/gateways/{id}/"), Some(&update_body(&name)))
                        .await;
                assert_eq!(
                    code, 202,
                    "case {case:?}: the update that leaves it UPDATING must be accepted, got \
                     {code} ({updated})"
                );
                hold_transient(&engine, &id);
            }
            Setup::Terminal => force_terminal_status(&engine, &id, status_wanted),
            Setup::Deleted => {
                let (code, accepted) = delete_gateway(&router, &id).await;
                assert_eq!(
                    code, 202,
                    "case {case:?}: the first delete must be accepted, got {code} ({accepted})"
                );
            }
        }

        let (code, read) = get_gateway(&router, &id).await;
        assert_eq!(
            (code, text(&read, "status").as_str()),
            (200, status_wanted),
            "case {case:?}: the row needs the gateway reporting {status_wanted}, got {code} {} \
             ({read})",
            text(&read, "status")
        );
        // The instant the clock owes the gateway's removal at, before this row's delete: an
        // accepted deletion must not be re-armed by a repeat of it.
        let removal_before = gateway_record(&engine, &id).removal_due_at;

        let (code, answered) = delete_gateway(&router, &id).await;
        assert_eq!(
            (code, text(&answered, "gatewayId"), text(&answered, "status")),
            (202, id.clone(), "DELETING".to_string()),
            "case {case:?}: expected HTTP 202 reporting this gateway in DELETING, got {code} \
             ({answered})"
        );
        let removal_after = gateway_record(&engine, &id).removal_due_at;
        assert!(
            removal_after.is_some(),
            "case {case:?}: an accepted deletion owes the gateway's removal, got none"
        );
        if let Some(before) = removal_before {
            assert_eq!(
                removal_after,
                Some(before),
                "case {case:?}: the repeat of a deletion already under way must not re-arm the \
                 removal armed at {before:?}, got {removal_after:?}"
            );
        }

        let (code, deleting) = get_gateway(&router, &id).await;
        assert_eq!(
            (code, text(&deleting, "status").as_str()),
            (200, "DELETING"),
            "case {case:?}: the accepted deletion is readable in DELETING, got {code} {} \
             ({deleting})",
            text(&deleting, "status")
        );

        let (code, gone) = await_gone(&router, &id, case).await;
        assert_eq!(
            (code, error_code(&gone).as_str(), text(&gone, "message")),
            (404, "ResourceNotFoundException", GATEWAY_NOT_FOUND.to_string()),
            "case {case:?}: once the removal is due every read is the modelled 404, got {code} \
             ({gone})"
        );
    }
}
