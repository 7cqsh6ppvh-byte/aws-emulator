// SPDX-License-Identifier: CC0-1.0

//! Who owes a connector's asynchronous transitions, and when they are materialised.
//!
//! THE RULE pinned here: every asynchronous change this control plane starts —
//! provisioning a new connector (`PENDING` -> `ACTIVE`), an update
//! (`LastUpdateStatus` `InProgress` -> `Successful`) and a deletion (`DELETING` ->
//! the record is gone) — is owed by the CLOCK. The call that starts it reports the
//! transient value in its own answer; the record keeps that value until the instant
//! the change falls due; and the FIRST call at or after that instant reports the
//! reached value, whichever operation makes it and whether or not anything was
//! called in between. No client action brings the change forward, no number of
//! reads advances it, and none is needed to materialise it: a client that polls
//! converges, and a client that polls nothing finds the change already made on its
//! next call.
//!
//! WHEN each change falls due follows from that. Provisioning and an update are owed from
//! the call that starts them: everything their outcome depends on — the subnets, the groups
//! and the operator role a connector names, the configuration an update carries — is
//! resolved and persisted by that call, so nothing is left for the clock to wait for. That
//! is what the documented convergence needs: `CreateNetworkConnector` tells a client to
//! "use `GetNetworkConnector` to poll the connector state until it reaches `ACTIVE`" and an
//! update's status "transitions through `InProgress` to `Successful`", so the loop a client
//! is told to run reaches the reached value on its FIRST look rather than charging it a
//! span of wall clock for every lifecycle step it takes. A deletion keeps a window of its
//! own, because the model states a behaviour over it that no instantaneous removal could
//! serve — `DeleteNetworkConnector` is idempotent, "calling delete on a connector that is
//! already deleting ... succeeds without error", while a delete of an identifier
//! this account holds no connector for is the modelled `ResourceNotFoundException`.
//!
//! The state gates (`UpdateNetworkConnector`'s "the connector must be in `ACTIVE`
//! state to accept updates" and `DeleteNetworkConnector`'s "you can delete
//! connectors in `ACTIVE` or `FAILED` states") are stated over a connector whose
//! provisioning the clock still owes, which is a record carrying a due instant it
//! has not reached — whatever put it there and whenever that instant is.
//!
//! The cases below put a transition on either side of its due instant by moving the
//! instant the record itself carries, so each assertion is decided by the rule
//! rather than by how fast the host runs. An assertion that a transition has NOT been
//! reached is one of those: whether the record still owes it is what the due instant says,
//! never how long the host took between two calls. Convergence is always looked for as a
//! CONDITION and never as a span, and the fully unarranged client loop is
//! [`a_client_that_polls_get_reaches_active`]. The request helpers are the lifecycle suite's,
//! so this suite drives the emulator over HTTP exactly as a client does.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use serde_json::json;
use service_com_amazonaws_lambdacore_lambdacoreapiservice::state::service_state;
use smithy_server_runtime::MultiServiceRouter;

use super::network_connector_lifecycle::{
    assert_conflict, at, create, delete, emulator, emulator_with_engine, get, list, list_versions,
    minimal_create, poll_until, text, update, vpc_egress, Answer, OPERATOR_ROLE,
};

/// How far in the past a case puts a due instant it wants already reached: long
/// enough that the call under test cannot arrive before it.
///
/// `pub(crate)` with [`reschedule`]: the sibling suite
/// `timestamp_and_state_reason_wire` decides its cases by the same clock rather than
/// keeping a second copy of this arrangement.
pub(crate) const ALREADY_DUE: Duration = Duration::from_secs(60);

/// How far in the future a case puts a due instant it wants NOT reached: long
/// enough that no call of a case can arrive after it.
pub(crate) const NOT_YET_DUE: Duration = Duration::from_secs(3_600);

/// How long the one poll loop here keeps looking before it gives up. Generous: the
/// condition is owed by the emulator's clock and nothing here measures how long it
/// took to fall due.
const DEADLINE: Duration = Duration::from_secs(120);

/// How long that poll loop waits between two looks.
const BETWEEN_LOOKS: Duration = Duration::from_millis(25);

/// The subnet an update asks for: never the one `minimal_create` stored, so the
/// update is a configuration CHANGE and therefore appends a version.
const UPDATED_SUBNET: &str = "subnet-0fedcba9876543210";

/// Move the instant at which everything the clock owes the connector `name` falls
/// due, and answer how many owed changes were moved.
///
/// Only the due INSTANT is touched: the state the connector is in, and what the
/// clock owes it, stay exactly what the service itself wrote. That is what lets a
/// case ask "what does the first call after this instant report?" without racing a
/// span.
fn owed_changes_fall_due_at(
    engine: &Arc<engine::InMemoryEngine>,
    name: &str,
    due: SystemTime,
) -> usize {
    let store = service_state(&**engine).expect("the shared engine holds this service's store");
    let mut store = store.lock();
    let connector = store
        .connectors
        .get_mut(name)
        .unwrap_or_else(|| panic!("the service stored a connector named {name:?}"));
    let mut moved = 0;
    if let Some(pending) = connector.pending.as_mut() {
        pending.due = due;
        moved += 1;
    }
    if let Some(pending) = connector.pending_update.as_mut() {
        pending.due = due;
        moved += 1;
    }
    for version in connector.versions.values_mut() {
        if let Some(pending) = version.pending.as_mut() {
            pending.due = due;
            moved += 1;
        }
    }
    moved
}

/// The same, asserting the call under test left the clock something to owe — a case
/// that moved nothing would prove nothing.
pub(crate) fn reschedule(engine: &Arc<engine::InMemoryEngine>, name: &str, case: &str, due: SystemTime) {
    let moved = owed_changes_fall_due_at(engine, name, due);
    assert!(
        moved > 0,
        "case {case:?}: the call under test must leave the clock a change to owe {name:?}, \
         but the record carries none"
    );
}

/// Which operation a case takes its report of the connector through: every operation
/// this service answers that reports a connector's state, and — for the one that
/// accepts every identifier form — each of those forms.
#[derive(Clone, Copy, Debug)]
enum Report {
    GetByName,
    GetById,
    GetByUnqualifiedArn,
    GetByVersionQualifiedArn,
    ListConnectors,
    ListVersions,
}

/// Every form, so no row's shape can be special-cased.
const EVERY_REPORT: [Report; 6] = [
    Report::GetByName,
    Report::GetById,
    Report::GetByUnqualifiedArn,
    Report::GetByVersionQualifiedArn,
    Report::ListConnectors,
    Report::ListVersions,
];

/// The connector's identity, as the create reported it.
struct Created {
    name: String,
    id: String,
    arn: String,
}

/// Create a connector and assert the create itself carries the transient state the
/// model documents for it ("the network connector starts in `PENDING` state").
async fn create_connector(router: &MultiServiceRouter, case: &str, name: &str) -> Created {
    let created = create(router, minimal_create(name)).await;
    assert_eq!(
        created.status, 202,
        "case {case:?}: creating {name:?} must succeed, got {} with {:?}",
        created.status, created.body
    );
    assert_eq!(
        text(&created.body, "/State"),
        "PENDING",
        "case {case:?}: the create that starts provisioning carries the transient state \
         itself, got {:?}",
        at(&created.body, "/State")
    );
    Created {
        name: name.to_string(),
        id: text(&created.body, "/Id"),
        arn: text(&created.body, "/Arn"),
    }
}

/// The `State` `report` reports for `connector`.
async fn reported_state(
    router: &MultiServiceRouter,
    report: Report,
    connector: &Created,
) -> String {
    match report {
        Report::GetByName => text(&get(router, &connector.name).await.body, "/State"),
        Report::GetById => text(&get(router, &connector.id).await.body, "/State"),
        Report::GetByUnqualifiedArn => text(&get(router, &connector.arn).await.body, "/State"),
        Report::GetByVersionQualifiedArn => {
            text(&get(router, &format!("{}:1", connector.arn)).await.body, "/State")
        }
        Report::ListConnectors => {
            text(&list(router, "").await.body, "/NetworkConnectors/0/State")
        }
        Report::ListVersions => text(
            &list_versions(router, &connector.name, "").await.body,
            "/NetworkConnectorVersions/0/State",
        ),
    }
}

/// Look again until `condition` holds of what `GetNetworkConnector` answers for
/// `identifier`. Panics naming `what` when the deadline passes.
async fn poll_get(
    router: &MultiServiceRouter,
    identifier: &str,
    what: &str,
    condition: impl Fn(&Answer) -> bool,
) -> Answer {
    poll_until(
        &format!("{identifier:?} {what}"),
        move || get(router, identifier),
        condition,
    )
    .await
}

/// Look again through `report` until it reports `ACTIVE` — the convergence
/// `CreateNetworkConnector` documents. The loop looks for the CONDITION, so it holds whether
/// the provisioning has already fallen due at the instant of the first look or falls due while
/// it looks. Panics naming `case` when the deadline passes.
async fn poll_report_until_active(
    router: &MultiServiceRouter,
    report: Report,
    connector: &Created,
    case: &str,
) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let state = reported_state(router, report, connector).await;
        if state == "ACTIVE" {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the documented poll never reached ACTIVE, last report {state:?}"
        );
        std::thread::sleep(BETWEEN_LOOKS);
    }
}

/// Assert `answer` is the modelled 409 for a request the connector's state refuses.
/// The SENTENCE each such refusal states is the `state_gate_refusal_wording` suite's
/// rule; what is pinned here is only that the gate exists while the clock still owes
/// the provisioning.
fn assert_state_gate(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 409,
        "case {case:?}: a connector that is still provisioning refuses this call with HTTP \
         409, got {} with {:?}",
        answer.status, answer.body
    );
    let code = text(&answer.body, "/__type");
    assert!(
        code.ends_with("ResourceConflictException"),
        "case {case:?}: expected the modelled ResourceConflictException, got {code:?} with {:?}",
        answer.body
    );
}

/// RULE, first half: the first call taken at or after the instant provisioning falls
/// due reports `ACTIVE` — whichever operation makes it, even when it is the first
/// call since the create, and nothing is withheld for a later one.
///
/// The rows span every operation that reports a connector's state and every
/// identifier form the one that takes an identifier admits.
#[tokio::test]
async fn the_first_call_after_provisioning_falls_due_reports_active() {
    for report in EVERY_REPORT {
        let case = format!("provisioning reported through {report:?}");
        let (router, engine) = emulator_with_engine();
        let connector = create_connector(&router, &case, "provisioned").await;
        reschedule(
            &engine,
            &connector.name,
            &case,
            SystemTime::now() - ALREADY_DUE,
        );

        let first = reported_state(&router, report, &connector).await;
        assert_eq!(
            first, "ACTIVE",
            "case {case:?}: the FIRST call after provisioning fell due must report the state \
             the connector reached, got {first:?}"
        );
        // And the report is stable: materialising what the clock owed is not an event a
        // later caller sees differently.
        let again = reported_state(&router, report, &connector).await;
        assert_eq!(
            again, "ACTIVE",
            "case {case:?}: a second report of the settled connector answers the same state, \
             got {again:?}"
        );
    }
}

/// RULE, second half: until provisioning falls due the connector stays `PENDING`, no
/// matter how many times it is reported, and the state gates the model states over
/// that window refuse an update and a delete. Reading a resource neither advances
/// nor spends what the clock owes it.
///
/// The rows span every reporting operation and every identifier form again, each
/// taken twice, plus the two operations the state gate refuses.
#[tokio::test]
async fn no_number_of_reads_brings_provisioning_forward() {
    let case = "provisioning the clock does not owe yet";
    let (router, engine) = emulator_with_engine();
    let connector = create_connector(&router, case, "still-provisioning").await;
    reschedule(
        &engine,
        &connector.name,
        case,
        SystemTime::now() + NOT_YET_DUE,
    );

    for look in 1..=2 {
        for report in EVERY_REPORT {
            let state = reported_state(&router, report, &connector).await;
            assert_eq!(
                state, "PENDING",
                "case {case:?}: look {look} through {report:?} must still report PENDING, got \
                 {state:?}"
            );
        }
    }

    let refused_update = update(
        &router,
        &connector.id,
        json!({ "Configuration": vpc_egress(&[UPDATED_SUBNET], &[], None, None) }),
    )
    .await;
    assert_state_gate(&format!("{case}: an update"), &refused_update);
    let refused_delete = delete(&router, &connector.id).await;
    assert_state_gate(&format!("{case}: a delete"), &refused_delete);

    let after_refusals = reported_state(&router, Report::GetByName, &connector).await;
    assert_eq!(
        after_refusals, "PENDING",
        "case {case:?}: neither refusal moved the connector, got {after_refusals:?}"
    );

    // The reads did not spend the change either: once the clock reaches it, the next call
    // reports it, with no extra poll earned or needed.
    reschedule(
        &engine,
        &connector.name,
        case,
        SystemTime::now() - ALREADY_DUE,
    );
    let settled = reported_state(&router, Report::GetByName, &connector).await;
    assert_eq!(
        settled, "ACTIVE",
        "case {case:?}: the call after provisioning fell due reports ACTIVE, got {settled:?}"
    );
}

/// The same rule over the other two transitions this control plane starts: an
/// update's `LastUpdateStatus` ("transitions through `InProgress` to `Successful`")
/// and a deletion ("the connector transitions to `DELETING` state ... after deletion
/// completes, subsequent calls to GetNetworkConnector return
/// `ResourceNotFoundException`").
#[tokio::test]
async fn an_update_and_a_deletion_are_owed_by_the_clock_the_same_way() {
    let case = "an update in flight";
    let (router, engine) = emulator_with_engine();
    let connector = create_connector(&router, case, "settling").await;
    reschedule(
        &engine,
        &connector.name,
        case,
        SystemTime::now() - ALREADY_DUE,
    );

    let updated = update(
        &router,
        &connector.name,
        json!({ "Configuration": vpc_egress(&[UPDATED_SUBNET], &[], None, None) }),
    )
    .await;
    assert_eq!(
        updated.status, 202,
        "case {case:?}: an ACTIVE connector accepts the update, got {} with {:?}",
        updated.status, updated.body
    );
    assert_eq!(
        text(&updated.body, "/LastUpdateStatus"),
        "InProgress",
        "case {case:?}: the update that starts the work carries the transient status itself, \
         got {:?}",
        at(&updated.body, "/LastUpdateStatus")
    );

    reschedule(
        &engine,
        &connector.name,
        case,
        SystemTime::now() + NOT_YET_DUE,
    );
    for look in 1..=2 {
        let reported = get(&router, &connector.name).await;
        assert_eq!(
            text(&reported.body, "/LastUpdateStatus"),
            "InProgress",
            "case {case:?}: look {look} must still report the update in flight, got {:?}",
            at(&reported.body, "/LastUpdateStatus")
        );
        let versions = list_versions(&router, &connector.name, "").await;
        assert_eq!(
            at(&versions.body, "/NetworkConnectorVersions/1/State"),
            json!("PENDING"),
            "case {case:?}: look {look} must report the appended version as still \
             provisioning, got {:?}",
            versions.body
        );
    }

    reschedule(
        &engine,
        &connector.name,
        case,
        SystemTime::now() - ALREADY_DUE,
    );
    let finished = get(&router, &connector.name).await;
    assert_eq!(
        text(&finished.body, "/LastUpdateStatus"),
        "Successful",
        "case {case:?}: the first call after the update fell due reports Successful, got {:?}",
        at(&finished.body, "/LastUpdateStatus")
    );
    let versions = list_versions(&router, &connector.name, "").await;
    assert_eq!(
        at(&versions.body, "/NetworkConnectorVersions/1/State"),
        json!("ACTIVE"),
        "case {case:?}: the appended version settles with the update, got {:?}",
        versions.body
    );

    // A deletion is the same shape of change, with the record's removal as its outcome.
    let case = "a deletion in flight";
    let removed = delete(&router, &connector.name).await;
    assert_eq!(
        removed.status, 202,
        "case {case:?}: deleting an ACTIVE connector is accepted, got {} with {:?}",
        removed.status, removed.body
    );
    assert_eq!(
        text(&removed.body, "/State"),
        "DELETING",
        "case {case:?}: the delete that starts the cleanup carries the transient state \
         itself, got {:?}",
        at(&removed.body, "/State")
    );

    reschedule(
        &engine,
        &connector.name,
        case,
        SystemTime::now() + NOT_YET_DUE,
    );
    for look in 1..=2 {
        let reported = get(&router, &connector.name).await;
        assert_eq!(
            reported.status, 200,
            "case {case:?}: look {look} still names a connector this account has, got {} with \
             {:?}",
            reported.status, reported.body
        );
        assert_eq!(
            text(&reported.body, "/State"),
            "DELETING",
            "case {case:?}: look {look} reports the connector as deleting, got {:?}",
            at(&reported.body, "/State")
        );
    }

    reschedule(
        &engine,
        &connector.name,
        case,
        SystemTime::now() - ALREADY_DUE,
    );
    let gone = get(&router, &connector.name).await;
    assert_eq!(
        gone.status, 404,
        "case {case:?}: the first call after the deletion fell due refuses the identifier, \
         got {} with {:?}",
        gone.status, gone.body
    );
    let code = text(&gone.body, "/__type");
    assert!(
        code.ends_with("ResourceNotFoundException"),
        "case {case:?}: expected the modelled ResourceNotFoundException, got {code:?} with {:?}",
        gone.body
    );
    let listed = list(&router, "").await;
    assert_eq!(
        at(&listed.body, "/NetworkConnectors"),
        json!([]),
        "case {case:?}: a connector whose deletion completed is listed nowhere, got {:?}",
        listed.body
    );
}

/// The convergence `CreateNetworkConnector` tells a client to rely on, over the
/// emulator's own clock and with nothing arranged: a client that creates a connector
/// and polls `GetNetworkConnector` reaches `ACTIVE`, and the connector stays there.
///
/// The loop looks for the CONDITION rather than waiting a span, so the case says
/// nothing about how long the transition takes — only that it falls due without any
/// call to make it.
#[tokio::test]
async fn a_client_that_polls_get_reaches_active() {
    let case = "a polling client";
    let router = emulator();
    let connector = create_connector(&router, case, "polled").await;

    let settled = poll_get(&router, &connector.id, "reached ACTIVE", |answer| {
        answer.status == 200 && text(&answer.body, "/State") == "ACTIVE"
    })
    .await;
    assert_eq!(
        text(&settled.body, "/Id"),
        connector.id,
        "case {case:?}: the poll reports the connector the create minted, got {:?}",
        at(&settled.body, "/Id")
    );
    assert_eq!(
        text(&settled.body, "/State"),
        "ACTIVE",
        "case {case:?}: the poll converges on ACTIVE, got {:?}",
        at(&settled.body, "/State")
    );

    let later = get(&router, &connector.id).await;
    assert_eq!(
        text(&later.body, "/State"),
        "ACTIVE",
        "case {case:?}: a connector AWS reports ACTIVE stays ACTIVE, got {:?}",
        at(&later.body, "/State")
    );
    let listed = list(&router, "?State=ACTIVE").await;
    assert_eq!(
        at(&listed.body, "/NetworkConnectors/0/Name"),
        json!(connector.name),
        "case {case:?}: the settled connector is listed among the ACTIVE ones, got {:?}",
        listed.body
    );
}

/// Every configuration a convergence row creates its connector from: the members
/// `NetworkConnectorVpcEgressConfiguration` declares, varied one at a time (`SubnetIds`
/// 1..16, `SecurityGroupIds` 0..16, `NetworkProtocol` one of `IPv4` / `DualStack`,
/// `AssociatedComputeResourceTypes` one of `MicroVm` / `WebFunction`, per
/// `smithy_query(query="shape",shape="NetworkConnectorVpcEgressConfiguration")`), paired
/// with a `Name` shape the model admits. Convergence is a property of the lifecycle, so no
/// row may be the one request shape a recording happened to carry.
fn converging_rows() -> Vec<(&'static str, &'static str, serde_json::Value)> {
    vec![
        (
            "one subnet, nothing else named",
            "converging",
            vpc_egress(&["subnet-0123456789abcdef0"], &[], None, None),
        ),
        (
            "two subnets and two groups, IPv4 for MicroVm",
            "converging_02",
            vpc_egress(
                &["subnet-0123456789abcdef0", "subnet-0fedcba9876543210"],
                &["sg-0123456789abcdef0", "sg-00112233445566778"],
                Some("IPv4"),
                Some("MicroVm"),
            ),
        ),
        (
            "a dual-stack connector for a WebFunction",
            "c",
            vpc_egress(
                &["subnet-00112233445566778"],
                &["sg-0a1b2c3d4e5f60718"],
                Some("DualStack"),
                Some("WebFunction"),
            ),
        ),
        (
            "three subnets, no groups, name spelled like an id",
            "nc-00000000000000ff",
            vpc_egress(
                &[
                    "subnet-0123456789abcdef0",
                    "subnet-0fedcba9876543210",
                    "subnet-0a1b2c3d4e5f60718",
                ],
                &[],
                Some("IPv4"),
                None,
            ),
        ),
    ]
}

/// Create the row's connector and assert its own answer carries the transient state.
/// Answers the identity the create reported.
async fn start_provisioning(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    configuration: serde_json::Value,
) -> Created {
    let created = create(
        router,
        json!({
            "Name": name,
            "Configuration": configuration,
            "OperatorRole": OPERATOR_ROLE,
        }),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "case {case:?}: creating {name:?} must succeed, got {} with {:?}",
        created.status, created.body
    );
    assert_eq!(
        text(&created.body, "/State"),
        "PENDING",
        "case {case:?}: the create that starts provisioning carries the transient state \
         itself, got {:?}",
        at(&created.body, "/State")
    );
    Created {
        name: name.to_string(),
        id: text(&created.body, "/Id"),
        arn: text(&created.body, "/Arn"),
    }
}

/// RULE, end to end: a connector whose provisioning the clock still owes is `PENDING` to
/// every call that reports it, so both refusals the model states over that window are
/// reachable — the update is refused with the modelled 409 naming the connector's `Id` and
/// the state spelled as a word, the delete with the one stating the state's wire value —
/// and neither refusal changes the record. Once the provisioning falls due, the very same
/// update and the very same delete are served.
///
/// The provisioning a create starts is owed from the create itself, so a row holds it open
/// by moving the due instant the record carries ([`reschedule`]) instead of racing a span:
/// what the rows prove is that the refusals are stated over the record the clock still owes
/// something, not over how long ago the create was. The rows span the configuration and
/// `Name` the connector was created from ([`converging_rows`]) and the configuration the
/// update asks for (the next row's, so no row's request shape is the one that is refused or
/// the one that is served). The SENTENCE of each refusal over the whole state class is the
/// `state_gate_refusal_wording` suite's.
#[tokio::test]
async fn the_calls_a_provisioning_connector_refuses_are_served_once_it_falls_due() {
    let rows = converging_rows();
    for (index, (row, name, configuration)) in rows.iter().enumerate() {
        let case = format!("a connector created as {row}");
        let (router, engine) = emulator_with_engine();
        let connector = start_provisioning(&router, &case, name, configuration.clone()).await;
        // What the update asks for: another row's configuration, never the stored one.
        let requested = rows[(index + 1) % rows.len()].2.clone();
        let stored_subnets = at(configuration, "/VpcEgressConfiguration/SubnetIds");
        let asked_subnets = at(&requested, "/VpcEgressConfiguration/SubnetIds");

        // The ENIs are notionally still being provisioned, so the connector is reported in
        // the state the create's own answer carried.
        reschedule(&engine, &connector.name, &case, SystemTime::now() + NOT_YET_DUE);
        let while_pending = get(&router, &connector.id).await;
        assert_eq!(
            text(&while_pending.body, "/State"),
            "PENDING",
            "case {case:?}: a read taken while the provisioning is still owed reports the \
             connector as provisioning, got {:?}",
            at(&while_pending.body, "/State")
        );

        // "The connector must be in ACTIVE state to accept updates."
        let refused_update = update(
            &router,
            &connector.id,
            json!({ "Configuration": requested.clone() }),
        )
        .await;
        assert_conflict(
            &format!("{case}: an update while it provisions"),
            &refused_update,
            &format!(
                "Network connector {} is in state Pending and cannot be updated. Only ACTIVE \
                 connectors can be updated.",
                connector.id
            ),
        );
        let after_update = get(&router, &connector.name).await;
        assert_eq!(
            text(&after_update.body, "/State"),
            "PENDING",
            "case {case:?}: a refused update must not move the connector, got {:?}",
            at(&after_update.body, "/State")
        );
        assert_eq!(
            at(
                &after_update.body,
                "/Configuration/VpcEgressConfiguration/SubnetIds"
            ),
            stored_subnets,
            "case {case:?}: a refused update must leave the stored configuration standing, \
             got {:?}",
            at(
                &after_update.body,
                "/Configuration/VpcEgressConfiguration/SubnetIds"
            )
        );
        assert_eq!(
            at(&after_update.body, "/LatestVersion"),
            json!(1),
            "case {case:?}: a refused update appends no version, got {:?}",
            at(&after_update.body, "/LatestVersion")
        );

        // "You can delete connectors in ACTIVE or FAILED states."
        let refused_delete = delete(&router, &connector.id).await;
        assert_conflict(
            &format!("{case}: a delete while it provisions"),
            &refused_delete,
            "Network connector is in PENDING state and cannot be deleted",
        );
        let after_delete = get(&router, &connector.name).await;
        assert_eq!(
            text(&after_delete.body, "/State"),
            "PENDING",
            "case {case:?}: a refused delete must leave the connector provisioning, got {:?}",
            at(&after_delete.body, "/State")
        );

        // The positive controls: once the provisioning falls due, the same two calls are the
        // ones AWS serves.
        reschedule(&engine, &connector.name, &case, SystemTime::now() - ALREADY_DUE);
        let settled = poll_get(&router, &connector.id, "reaches ACTIVE", |answer| {
            answer.status == 200 && text(&answer.body, "/State") == "ACTIVE"
        })
        .await;
        assert_eq!(
            text(&settled.body, "/State"),
            "ACTIVE",
            "case {case:?}: the documented poll converges on ACTIVE, got {:?}",
            at(&settled.body, "/State")
        );

        let accepted = update(&router, &connector.id, json!({ "Configuration": requested })).await;
        assert_eq!(
            accepted.status, 202,
            "case {case:?}: an ACTIVE connector accepts the update it refused, got {} with {:?}",
            accepted.status, accepted.body
        );
        assert_eq!(
            text(&accepted.body, "/LastUpdateStatus"),
            "InProgress",
            "case {case:?}: the accepted update carries the transient status itself, got {:?}",
            at(&accepted.body, "/LastUpdateStatus")
        );
        let converged = poll_get(
            &router,
            &connector.name,
            "reports the update as Successful",
            |answer| {
                answer.status == 200 && text(&answer.body, "/LastUpdateStatus") == "Successful"
            },
        )
        .await;
        assert_eq!(
            at(
                &converged.body,
                "/Configuration/VpcEgressConfiguration/SubnetIds"
            ),
            asked_subnets,
            "case {case:?}: the accepted update is what the settled connector reports, got {:?}",
            at(
                &converged.body,
                "/Configuration/VpcEgressConfiguration/SubnetIds"
            )
        );

        let removed = delete(&router, &connector.id).await;
        assert_eq!(
            removed.status, 202,
            "case {case:?}: an ACTIVE connector accepts the delete it refused, got {} with {:?}",
            removed.status, removed.body
        );
        assert_eq!(
            text(&removed.body, "/State"),
            "DELETING",
            "case {case:?}: the accepted delete carries the transient state itself, got {:?}",
            at(&removed.body, "/State")
        );
        let gone = poll_get(&router, &connector.name, "is forgotten", |answer| {
            answer.status == 404
        })
        .await;
        let code = text(&gone.body, "/__type");
        assert!(
            code.ends_with("ResourceNotFoundException"),
            "case {case:?}: a connector whose deletion completed names nothing, got {code:?} \
             with {:?}",
            gone.body
        );
    }
}

/// CONVERGENCE as the documented client experiences it: the create's own answer carries the
/// transient, a report taken while the clock still owes the provisioning STILL finds the
/// connector provisioning — which is what makes `PENDING` a state `GetNetworkConnector`
/// reports and the refusals stated over that window reachable — and the documented poll
/// converges on `ACTIVE` once it has fallen due, after which the connector stays there.
///
/// Each half of a row is put on its side of the provisioning by moving the due instant the
/// record carries ([`reschedule`]), as every other case here does: the transition is owed by
/// the clock AT THAT INSTANT, so which value a report carries follows from the record and not
/// from how fast the host got the next call in. The convergence itself is still looked for as
/// a CONDITION and never as a span, and the fully unarranged client loop —  create, then poll
/// `GetNetworkConnector` over the emulator's own clock — is
/// [`a_client_that_polls_get_reaches_active`].
///
/// The rows span the configuration and `Name` the connector was created from
/// ([`converging_rows`]), each paired with a different operation to report it through.
/// WHICH operation reports a still-provisioning or a settled connector is spanned over every
/// form by [`the_first_call_after_provisioning_falls_due_reports_active`] and
/// [`no_number_of_reads_brings_provisioning_forward`].
#[tokio::test]
async fn a_client_that_polls_after_the_create_converges_on_active() {
    for (index, (row, name, configuration)) in converging_rows().into_iter().enumerate() {
        let report = EVERY_REPORT[index % EVERY_REPORT.len()];
        let case = format!("{row}, reported through {report:?}");
        let (router, engine) = emulator_with_engine();
        let connector = start_provisioning(&router, &case, name, configuration).await;

        reschedule(&engine, &connector.name, &case, SystemTime::now() + NOT_YET_DUE);
        let first = reported_state(&router, report, &connector).await;
        assert_eq!(
            first, "PENDING",
            "case {case:?}: a report taken while the clock still owes the provisioning must \
             carry it, got {first:?}"
        );

        reschedule(&engine, &connector.name, &case, SystemTime::now() - ALREADY_DUE);
        poll_report_until_active(&router, report, &connector, &case).await;
        let again = reported_state(&router, report, &connector).await;
        assert_eq!(
            again, "ACTIVE",
            "case {case:?}: a connector that reached ACTIVE stays ACTIVE, got {again:?}"
        );
    }
}

/// The same for the other work a call of this control plane starts: an accepted
/// `UpdateNetworkConnector` carries `InProgress` in its own answer, carries it in every
/// report taken while the clock still owes the update, and the first report once it falls
/// due carries `LastUpdateStatus` `Successful` with the version the update appended
/// `ACTIVE`.
///
/// The rows span the configuration the update asks for ([`converging_rows`], whose
/// configurations all differ from the one the create stored), each paired with one of the
/// operations that report the update.
#[tokio::test]
async fn a_client_that_polls_after_an_update_converges_on_the_settled_status() {
    let probes = ["a read by name", "a read by id", "the version listing"];
    for (index, (row, name, configuration)) in converging_rows().into_iter().enumerate() {
        let probe = probes[index % probes.len()];
        let case = format!("{row}, probed through {probe}");
        let (router, engine) = emulator_with_engine();
        let connector = start_provisioning(
            &router,
            &case,
            name,
            vpc_egress(&["subnet-01234567890abcdef"], &[], None, None),
        )
        .await;
        // The update under test needs an ACTIVE connector, which the clock owes the new one.
        poll_report_until_active(&router, Report::GetById, &connector, &case).await;

        let updated = update(
            &router,
            &connector.id,
            json!({ "Configuration": configuration }),
        )
        .await;
        assert_eq!(
            updated.status, 202,
            "case {case:?}: an ACTIVE connector accepts the update, got {} with {:?}",
            updated.status, updated.body
        );
        assert_eq!(
            text(&updated.body, "/LastUpdateStatus"),
            "InProgress",
            "case {case:?}: the update that starts the work carries the transient status \
             itself, got {:?}",
            at(&updated.body, "/LastUpdateStatus")
        );

        // What the probe reports while the update is in flight, and what it reports once it
        // has settled. The in-flight half holds the due instant the record carries open,
        // because the update is owed from the call that started it.
        let (pointer, in_flight, settled) = match probe {
            "the version listing" => ("/NetworkConnectorVersions/1/State", "PENDING", "ACTIVE"),
            _ => ("/LastUpdateStatus", "InProgress", "Successful"),
        };
        reschedule(&engine, &connector.name, &case, SystemTime::now() + NOT_YET_DUE);
        let during = probed(&router, probe, &connector).await;
        assert_eq!(
            text(&during.body, pointer),
            in_flight,
            "case {case:?}: a report taken while the update is still owed must carry the work \
             in flight at {pointer}, got {:?}",
            at(&during.body, pointer)
        );

        reschedule(&engine, &connector.name, &case, SystemTime::now() - ALREADY_DUE);
        let router_ref = &router;
        let connector_ref = &connector;
        let converged = poll_until(
            &format!("{case}: {pointer} reaches {settled}"),
            move || probed(router_ref, probe, connector_ref),
            |answer| text(&answer.body, pointer) == settled,
        )
        .await;
        assert_eq!(
            text(&converged.body, pointer),
            settled,
            "case {case:?}: the poll must converge on {pointer} being {settled:?}, got {:?}",
            at(&converged.body, pointer)
        );
    }
}

/// RULE, with exactly ONE look per transition: the asynchronous work a call of this control
/// plane starts is still in flight to the call that FOLLOWS it, so the first report of the
/// record while that work is still owed carries the work in flight rather than its outcome.
/// This is what the states the model exposes rest on — `CreateNetworkConnector` tells a client
/// to "use `GetNetworkConnector` to poll the connector state until it reaches `ACTIVE`", which
/// is a loop over a state that read can report, and the refusals the model states over a
/// connector that is not `ACTIVE` are met by a client acting on one it has just created. Once
/// the work falls due, one look reports the state it reached.
///
/// The rows span what the rule generalises over: WHICH transition (provisioning a new
/// connector, and the update whose `LastUpdateStatus` "transitions through `InProgress` to
/// `Successful`" with the version it appends provisioning in turn), WHICH operation reports
/// it, and the configuration and `Name` the connector was created from
/// ([`converging_rows`]). Nothing here waits out a span: the due instant the record carries is
/// moved ([`reschedule`]) — held open for the look taken while the work is still owed,
/// reached for the one taken after it — so each half is exactly one look and neither is
/// decided by how fast the host runs.
#[tokio::test]
async fn the_call_after_the_one_that_starts_the_work_still_reports_it_in_flight() {
    for (index, (row, name, configuration)) in converging_rows().into_iter().enumerate() {
        let report = EVERY_REPORT[index % EVERY_REPORT.len()];
        let case = format!("{row}, reported through {report:?}");
        let (router, engine) = emulator_with_engine();
        let connector = start_provisioning(&router, &case, name, configuration).await;

        // Provisioning: the create's own answer carried PENDING, and this one look, taken
        // while the clock still owes the provisioning, reports it too.
        reschedule(&engine, &connector.name, &case, SystemTime::now() + NOT_YET_DUE);
        let first = reported_state(&router, report, &connector).await;
        assert_eq!(
            first, "PENDING",
            "case {case:?}: one look while the create's provisioning is still owed must report \
             it, got {first:?}"
        );
        reschedule(&engine, &connector.name, &case, SystemTime::now() - ALREADY_DUE);
        let settled = reported_state(&router, report, &connector).await;
        assert_eq!(
            settled, "ACTIVE",
            "case {case:?}: one look once the provisioning falls due must report the state it \
             reached, got {settled:?}"
        );

        // An update: its own answer carries the transient status, and the first report taken
        // while the update is still owed still carries that status, with the status the update
        // reached and the reached state of the version it appended one look after it falls due.
        let updated = update(
            &router,
            &connector.id,
            json!({ "Configuration": vpc_egress(&[UPDATED_SUBNET], &[], None, None) }),
        )
        .await;
        assert_eq!(
            updated.status, 202,
            "case {case:?}: the settled connector accepts the update, got {} with {:?}",
            updated.status, updated.body
        );
        assert_eq!(
            text(&updated.body, "/LastUpdateStatus"),
            "InProgress",
            "case {case:?}: the update that starts the work carries the transient status \
             itself, got {:?}",
            at(&updated.body, "/LastUpdateStatus")
        );

        reschedule(&engine, &connector.name, &case, SystemTime::now() + NOT_YET_DUE);
        let during = get(&router, &connector.name).await;
        assert_eq!(
            text(&during.body, "/LastUpdateStatus"),
            "InProgress",
            "case {case:?}: one look while the update is still owed must report it in flight, \
             got {:?}",
            at(&during.body, "/LastUpdateStatus")
        );

        reschedule(&engine, &connector.name, &case, SystemTime::now() - ALREADY_DUE);
        let after_update = get(&router, &connector.name).await;
        assert_eq!(
            text(&after_update.body, "/LastUpdateStatus"),
            "Successful",
            "case {case:?}: one look once the update falls due must report the status it \
             reached, got {:?}",
            at(&after_update.body, "/LastUpdateStatus")
        );
        let versions = list_versions(&router, &connector.name, "").await;
        assert_eq!(
            at(&versions.body, "/NetworkConnectorVersions/1/State"),
            json!("ACTIVE"),
            "case {case:?}: one look once it falls due must report the appended version in the \
             state its provisioning reached, got {:?}",
            versions.body
        );
    }
}

/// What `probe` reports about `connector`: one of the operations a client watches an update
/// through.
async fn probed(router: &MultiServiceRouter, probe: &str, connector: &Created) -> Answer {
    match probe {
        "a read by name" => get(router, &connector.name).await,
        "a read by id" => get(router, &connector.id).await,
        _ => list_versions(router, &connector.name, "").await,
    }
}
