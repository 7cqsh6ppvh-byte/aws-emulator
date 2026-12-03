// SPDX-License-Identifier: CC0-1.0

//! The PROVISIONING WINDOW of a new network connector, as a client that acts on the connector
//! it has just created meets it, over the same router the emulator serves from (the shared
//! `network_connector_lifecycle` harness).
//!
//! RULE under test: `CreateNetworkConnector` is asynchronous — the connector "starts in
//! `PENDING` state while ENIs are provisioned in your VPC" and a client is told to "use
//! `GetNetworkConnector` to poll the connector state until it reaches `ACTIVE`" — so that
//! window is open to the CALL THAT FOLLOWS the create, and not only to the create's own `202`.
//! Two things follow, and both have to hold at once:
//!
//! 1. `GetNetworkConnector` reports `PENDING` to the call taken straight after the create, and
//!    the two refusals the model states over a connector that is not `ACTIVE` are reachable
//!    there: `UpdateNetworkConnector` ("the connector must be in `ACTIVE` state to accept
//!    updates") and `DeleteNetworkConnector` ("you can delete connectors in `ACTIVE` or
//!    `FAILED` states") each answer the modelled `ResourceConflictException` (HTTP 409), and
//!    neither refusal changes the stored record.
//! 2. The window is a window and not a halt: once the provisioning has fallen due, with no
//!    call of any kind bringing it forward, the documented poll converges on `ACTIVE`, after
//!    which the very same update and the very same delete are served.
//!
//! The rows differ along which identifier form the mutation addresses the connector in — the
//! `Name`, the service-assigned `Id` and the `Arn` are all `Identifier` forms — since the
//! refusal is the resource's and not the reference's, and along the `Name` the connector was
//! created under. The refused update's own payload is a configuration the connector does not
//! hold, so a refusal that silently applied it would be caught by the read that follows.
//!
//! THAT THE WINDOW IS OPEN AT ALL is read off the RECORD the create wrote rather than raced:
//! the provisioning it owes falls due at the instant this service's own clock rule gives for
//! the create's own instant, which is strictly later, so the window has a length whatever the
//! host was doing. The calls of half 1 then have to meet a connector whose provisioning the
//! clock still owes, so each row holds that provisioning open by moving the due instant the
//! record carries (`lifecycle_convergence::reschedule`) and reaches that instant before half
//! 2: whether the record still owes the provisioning is what the due instant says, never how
//! long the host took between two calls. Nothing here waits for a span: every wait is the
//! harness's poll for the CONDITION.

use std::sync::Arc;
use std::time::SystemTime;

use serde_json::json;
use service_com_amazonaws_lambdacore_lambdacoreapiservice::state::{
    service_state, ASYNCHRONOUS_WORK_TAKES,
};

use crate::lifecycle_convergence::{reschedule, ALREADY_DUE, NOT_YET_DUE};
use crate::network_connector_lifecycle::{
    at, create, delete, emulator_with_engine, get, minimal_configuration, provisioned, text,
    update, update_settled, vpc_egress, Answer, OPERATOR_ROLE,
};

/// The configuration a row's refused update asks for: one the connector does not hold, so the
/// read that follows the refusal proves the refusal stored nothing.
fn asked_configuration() -> serde_json::Value {
    vpc_egress(
        &["subnet-0fedcba9876543210"],
        &["sg-0123456789abcdef0"],
        None,
        None,
    )
}

/// The `SubnetIds` every row's create stores, which a refused update must leave in place.
const CREATED_SUBNET: &str = "subnet-0123456789abcdef0";

/// The two instants the create left in the store for the connector `name`: the instant the
/// record was written at, and the instant the provisioning that create started falls due.
///
/// Both are the service's OWN, so comparing them states the length of the window without
/// reading the wall clock from the test at all.
fn created_and_due(engine: &Arc<engine::InMemoryEngine>, name: &str) -> (SystemTime, SystemTime) {
    let store = service_state(&**engine).expect("the shared engine holds this service's store");
    let store = store.lock();
    let connector = store
        .connectors
        .get(name)
        .unwrap_or_else(|| panic!("the service stored a connector named {name:?}"));
    let pending = connector.pending.as_ref().unwrap_or_else(|| {
        panic!("the create of {name:?} must leave the clock a provisioning to owe")
    });
    (connector.last_modified, pending.due)
}

/// Assert the create of `name` opened a provisioning window of a real length: the record it
/// wrote falls due strictly after the instant it recorded for itself, and no sooner than the
/// span this service publishes for the work it starts ([`ASYNCHRONOUS_WORK_TAKES`]) — so a call
/// that arrives inside the window is answered the transient rather than the reached state.
fn assert_window_has_length(engine: &Arc<engine::InMemoryEngine>, case: &str, name: &str) {
    let (recorded_at, due) = created_and_due(engine, name);
    assert!(
        due > recorded_at,
        "case {case:?}: the provisioning window is never zero, but the record falls due at \
         {due:?} having been written at {recorded_at:?}"
    );
    let window = due
        .duration_since(recorded_at)
        .expect("the due instant is later than the instant the record was written at");
    assert!(
        window >= ASYNCHRONOUS_WORK_TAKES,
        "case {case:?}: the provisioning is owed for the span this service publishes for \
         asynchronous work ({ASYNCHRONOUS_WORK_TAKES:?}), got {window:?}"
    );
}

/// Assert `answer` is the modelled conflict carrying `message` as its whole message.
fn assert_conflict(case: &str, answer: &Answer, message: &str) {
    assert_eq!(
        answer.status, 409,
        "case {case:?}: a connector that is still provisioning refuses this call with HTTP 409, \
         got {} with {:?}",
        answer.status, answer.body
    );
    let code = text(&answer.body, "/__type");
    assert!(
        code.ends_with("ResourceConflictException"),
        "case {case:?}: expected the modelled ResourceConflictException, got {code:?} with {:?}",
        answer.body
    );
    assert_eq!(
        text(&answer.body, "/message"),
        message,
        "case {case:?}: expected the refusal {message:?}, got {:?}",
        at(&answer.body, "/message")
    );
}

/// Assert the connector `identifier` names is still `PENDING` and still holds what the create
/// stored, so neither refusal above moved it or changed it.
async fn assert_untouched(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    identifier: &str,
) {
    let read = get(router, identifier).await;
    assert_eq!(
        text(&read.body, "/State"),
        "PENDING",
        "case {case:?}: a refused call leaves the connector provisioning, got {:?}",
        at(&read.body, "/State")
    );
    assert_eq!(
        at(
            &read.body,
            "/Configuration/VpcEgressConfiguration/SubnetIds"
        ),
        json!([CREATED_SUBNET]),
        "case {case:?}: a refused update stores nothing, got {:?}",
        at(
            &read.body,
            "/Configuration/VpcEgressConfiguration/SubnetIds"
        )
    );
}

/// RULE: the call a client takes while the create's provisioning is still owed finds the
/// connector `PENDING`, so both state refusals are reachable and neither changes the record —
/// and the documented poll then converges, after which the same two calls are served.
#[tokio::test]
async fn the_call_after_a_create_meets_the_provisioning_window() {
    // (the row, the Name the create uses, how the mutations address the connector)
    let rows: [(&str, &str, &str); 3] = [
        ("addressed by name", "window_by_name", "name"),
        ("addressed by id", "window_by_id", "id"),
        ("addressed by arn", "window_by_arn", "arn"),
    ];

    for (row, name, form) in rows {
        let (router, engine) = emulator_with_engine();
        let created = create(
            &router,
            json!({
                "Name": name,
                "Configuration": minimal_configuration(),
                "OperatorRole": OPERATOR_ROLE,
            }),
        )
        .await;
        assert_eq!(
            created.status, 202,
            "case {row:?}: creating {name:?} must succeed, got {} with {:?}",
            created.status, created.body
        );
        assert_eq!(
            text(&created.body, "/State"),
            "PENDING",
            "case {row:?}: the create carries the transient state itself, got {:?}",
            at(&created.body, "/State")
        );
        let id = text(&created.body, "/Id");
        let arn = text(&created.body, "/Arn");
        let identifier = match form {
            "name" => name.to_string(),
            "id" => id.clone(),
            _ => arn.clone(),
        };

        // The window the create opened has a length: the record it wrote falls due after the
        // instant it recorded for itself, so there is a window for the next call to arrive in.
        assert_window_has_length(&engine, row, name);

        // Half 1, with the provisioning the clock owes held open for exactly these calls.
        reschedule(&engine, name, row, SystemTime::now() + NOT_YET_DUE);

        // The read a client takes while the provisioning is still owed: the window is open
        // to it.
        let immediately = get(&router, &identifier).await;
        assert_eq!(
            text(&immediately.body, "/State"),
            "PENDING",
            "case {row:?}: the read taken while the create's provisioning is still owed \
             reports it, got {:?}",
            at(&immediately.body, "/State")
        );

        // The update refusal names the connector by the Id the SERVICE assigned it,
        // whichever form the request addressed, and the state spelled as a word.
        let refused_update = update(
            &router,
            &identifier,
            json!({ "Configuration": asked_configuration() }),
        )
        .await;
        assert_conflict(
            row,
            &refused_update,
            &format!(
                "Network connector {id} is in state Pending and cannot be updated. Only ACTIVE \
                 connectors can be updated."
            ),
        );
        assert_untouched(&router, row, &identifier).await;

        // The delete refusal names the state in its wire spelling and nothing else.
        let refused_delete = delete(&router, &identifier).await;
        assert_conflict(
            row,
            &refused_delete,
            "Network connector is in PENDING state and cannot be deleted",
        );
        assert_untouched(&router, row, &identifier).await;

        // Half 2 of the rule, from the instant the provisioning falls due: the window closes
        // on its own, so the documented poll converges — looking for the CONDITION, so it
        // holds whether the instant is reached at its first look or a later one — and the very
        // same calls are served.
        reschedule(&engine, name, row, SystemTime::now() - ALREADY_DUE);
        provisioned(&router, &identifier).await;
        let accepted_update = update(
            &router,
            &identifier,
            json!({ "Configuration": asked_configuration() }),
        )
        .await;
        assert_eq!(
            accepted_update.status, 202,
            "case {row:?}: the settled connector accepts the update it refused, got {} with {:?}",
            accepted_update.status, accepted_update.body
        );
        let settled = update_settled(&router, &identifier).await;
        assert_eq!(
            at(
                &settled.body,
                "/Configuration/VpcEgressConfiguration/SubnetIds"
            ),
            json!(["subnet-0fedcba9876543210"]),
            "case {row:?}: the accepted update is what the settled connector reports, got {:?}",
            at(
                &settled.body,
                "/Configuration/VpcEgressConfiguration/SubnetIds"
            )
        );
        let accepted_delete = delete(&router, &identifier).await;
        assert_eq!(
            accepted_delete.status, 202,
            "case {row:?}: the settled connector accepts the delete it refused, got {} with {:?}",
            accepted_delete.status, accepted_delete.body
        );
        assert_eq!(
            text(&accepted_delete.body, "/State"),
            "DELETING",
            "case {row:?}: the accepted delete carries the transient state itself, got {:?}",
            at(&accepted_delete.body, "/State")
        );
    }
}
