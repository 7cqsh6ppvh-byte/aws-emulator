// SPDX-License-Identifier: CC0-1.0

//! What a stored record HOLDS, and when it lets go, end to end over awsJson1_0.
//!
//! The rule under test: every record kind this service keeps after it is finished with —
//! an environment, a host, a connector — answers in ONE place whether a given record is
//! still one the service is working with, and every scarce thing a record holds is held
//! exactly as long as that one answer says so. A record is finished with only once its
//! own status enum has reached the terminal value its kind declares for a record that is
//! gone (`DELETED`, in each of `EnvironmentState`, `HostState` and `ConnectorState`:
//! `smithy_query(query="shape",shape="EnvironmentState,HostState,ConnectorState")`), so a
//! record that is still being provisioned — or on its way out but not gone yet — holds
//! everything it held.
//!
//! What each kind holds, and the operation that asks:
//!
//! * an environment holds its `environmentName` ("The name must be unique within the
//!   Amazon Web Services Region and Amazon Web Services account that you're creating the
//!   environment in", `environmentName` doc) and its `vpcId` ("The VPC cannot be used with
//!   any other deployed Amazon EVS environment", `vpcId` doc) — `CreateEnvironment`;
//! * it carries its VCF license keys, which `KEY_REUSE` "Verifies that the VCF license key
//!   is not used by another Amazon EVS environment" (`CheckType` doc) — the checks
//!   `GetEnvironment` reports;
//! * it holds the Elastic IP allocation its public HCX VLAN uses, which carries one
//!   association at a time — `AssociateEipToVlan`. That hold ends when the deletion is
//!   ACCEPTED rather than when it comes due, because "environment deletion also deletes
//!   the associated Amazon EVS VLAN subnets" (`DeleteEnvironment` doc) and an association
//!   is one "with the elastic network interface in the VLAN subnet" (`EipAssociation`
//!   doc);
//! * a host holds its DNS hostname ("DNS hostnames for hosts must be unique across Amazon
//!   EVS environments and within VCF", `HostInfoForCreate$hostName` doc) —
//!   `CreateEnvironmentHost` — and it OCCUPIES its environment, which "will only be
//!   enabled for deletion once the hosts are deleted" (`DeleteEnvironment` doc) —
//!   `DeleteEnvironment`;
//! * a connector holds its type ("You can create only one connector of each type per
//!   environment", `CreateEnvironmentConnector` doc) — `CreateEnvironmentConnector`; and
//! * an environment's deletion takes its connectors with it, so an environment that is
//!   finished with holds no connector that is not finished with either.
//!
//! What the rows span is the lifecycle STAGE the holding record is in when the call
//! arrives — the four of [`Stage`], which is what the rule generalises over — over each
//! record-and-thing pair above, plus the NUMBER of holders for the hosts that block a
//! deletion. Nothing here sleeps for a transition: a stage that is transient by
//! construction is reached by holding the transition the clock owes that record OPEN
//! ([`hold_transitions`]), so no case depends on how fast the host it runs on reaches the
//! next call.
//!
//! The harness (`emulator`, `call`, `create_settled`, `settle`) is the one
//! `environment_lifecycle` already owns, so every test drives the service the way a client
//! does: `POST /` with `X-Amz-Target: AmazonElasticVMwareService.<Operation>`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_evs_amazonelasticvmwareservice::state as evs_state;

use crate::create_environment_validation::{assert_aggregated_refusal, environment_count};
use crate::entitlement_connector::connector_in;
use crate::environment_health_checks::{check_of, create_with, license_info};
use crate::environment_lifecycle::{
    call, create_settled, emulator, error_type, settle, vlans_with_prefix, Emulator,
};
use crate::hcx_eip_associations::{create_public_hcx, hcx_vlan, register_elastic_ip};

/// The connector type the suites below create: one value of the modelled `ConnectorType`
/// (`smithy_query(query="shape",shape="ConnectorType")`).
const VCENTER: &str = "VCENTER";

/// A second `ConnectorType`, for a connector the environment holds beside its vCenter one
/// when a deletion is accepted.
const SDDC_MANAGER: &str = "SDDC_MANAGER";

/// A third `ConnectorType`, for the create made inside the window an accepted deletion
/// opens — a type the environment holds no record of at all, so nothing but the
/// environment's own state can refuse it.
const OPERATIONS_MANAGER: &str = "OPERATIONS_MANAGER";

/// The credential secret a connector create names, one `emulator()` holds for the account.
const SECRET_IDENTIFIER: &str = "evs/vcf-appliance-credentials";

/// The appliance the second create for an already held connector type names: another
/// appliance than the one the harness's connector fixture gives the stored record, so a
/// served second create cannot be the idempotent repeat of that record.
const OTHER_APPLIANCE_FQDN: &str = "vcenter-2.evs.example.com";

/// How far out a HELD transition's due instant is pushed: generous enough that no host,
/// however loaded, reaches the end of a case before it.
const HELD_OPEN: Duration = Duration::from_secs(3600);

/// The lifecycle stage the record that HOLDS the thing under test is in when the call that
/// asks for that thing arrives.
///
/// The four stages every record kind of this service passes through, named for what the
/// record is rather than for one kind's spelling of it: a `CREATING` environment, host or
/// connector is [`Stage::Provisioning`], a `CREATED`/`ACTIVE` one is [`Stage::Live`], a
/// `DELETING` one is [`Stage::TearingDown`] and a `DELETED` one is [`Stage::Finished`].
/// Only the last is a record this service is finished with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Minted, with the transition the clock owes it still outstanding.
    Provisioning,
    /// Provisioned: the transition the create owed it has come due.
    Live,
    /// Its teardown has been accepted, with the transition that teardown owes it still
    /// outstanding.
    TearingDown,
    /// Terminal: this service is finished with the record, which is kept only so a later
    /// read still reports the end of its life.
    Finished,
}

/// Hold every transition this service still owes OPEN, so a record that is on its way
/// somewhere stays where it is for the rest of the case.
///
/// The complement of `settle`, which brings every owed transition forward: this pushes
/// each stored due instant [`HELD_OPEN`] out instead, so a case about a record that is
/// still being provisioned or still being torn down never races the clock — and, like
/// `settle`, costs no wall-clock time.
///
/// Shared with every suite about a transient state, which is reached the same way
/// (`tests/all/connector_create_in_deleting_environment.rs` works inside the window an
/// accepted deletion opens); [`settle_held_transitions`] is how a case that held a
/// transition open still lets it come due.
pub(crate) fn hold_transitions(router: &Emulator) {
    move_owed_transitions(router, Instant::now() + HELD_OPEN);
}

/// Let every transition [`hold_transitions`] pushed out come due after all, and apply it.
///
/// The inverse of that hold: the stored due instants are pulled back to NOW and the
/// harness's own `settle` applies them, so a case can hold a record where it is and then
/// let the change the clock owed it happen — still without waiting for any instant.
pub(crate) fn settle_held_transitions(router: &Emulator) {
    move_owed_transitions(router, Instant::now());
    settle(router);
}

/// Move every transition this service still owes to `due_at`, whichever record owes it.
fn move_owed_transitions(router: &Emulator, due_at: Instant) {
    let state = evs_state::service_state(&*router.engine)
        .expect("the in-memory engine carries this service's store");
    let mut store = state.lock();
    for environment in store.environments.values_mut() {
        if let Some(pending) = environment.pending.as_mut() {
            pending.due_at = due_at;
        }
        for host in environment.hosts.values_mut() {
            if let Some(pending) = host.pending.as_mut() {
                pending.due_at = due_at;
            }
        }
        for connector in environment.connectors.values_mut() {
            if let Some(pending) = connector.pending.as_mut() {
                pending.due_at = due_at;
            }
        }
        for entitlement in environment.entitlements.values_mut() {
            if let Some(pending) = entitlement.pending.as_mut() {
                pending.due_at = due_at;
            }
        }
    }
}

/// Ten non-overlapping VLAN subnet blocks shifted to start at `10.0.<first>.0`, so a
/// second create into the SAME VPC asks for blocks that overlap neither the first
/// environment's VLAN subnets nor the service access subnet the harness places high in the
/// VPC's range — "Amazon EVS VLAN subnet CIDR blocks must not overlap with other subnets in
/// the VPC" (`InitialVlans` doc). The rows about a name and a VPC may fail no other
/// precondition, or the refusal they assert would not be about the hold under test.
///
/// The members come from the harness's own request builder, so this cannot drift from the
/// modelled `InitialVlans` shape.
fn vlans_shifted(first: u8) -> Value {
    let mut vlans = vlans_with_prefix(28);
    let members: Vec<String> = vlans
        .as_object()
        .expect("the VLAN fixture is an object")
        .keys()
        .cloned()
        .collect();
    for (index, member) in members.iter().enumerate() {
        let third_octet = first + (index as u8) * 2;
        vlans[member]["cidr"] = json!(format!("10.0.{third_octet}.0/28"));
    }
    vlans
}

/// Send one `CreateEnvironment` request and return the minted id, failing the case if it is
/// refused.
async fn create_environment(router: &Emulator, case: &str, request: &Value) -> String {
    let (status, body) = call(router, "CreateEnvironment", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the create expected HTTP 200, got {status} ({}) {body}",
        error_type(&body)
    );
    body["environment"]["environmentId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no environmentId in {body}"))
        .to_string()
}

/// Accept the deletion of one environment, failing the case if it is refused, and answer
/// the record the delete reported.
async fn delete_environment(router: &Emulator, case: &str, environment_id: &str) -> Value {
    let (status, body) = call(
        router,
        "DeleteEnvironment",
        &json!({ "environmentId": environment_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the delete of {environment_id} expected HTTP 200, got {status} ({}) \
         {body}",
        error_type(&body)
    );
    body["environment"].clone()
}

/// The `environment` record `GetEnvironment` reports — the reader that deliberately
/// reports a finished environment too.
async fn fetched_environment(router: &Emulator, case: &str, environment_id: &str) -> Value {
    let (status, body) = call(
        router,
        "GetEnvironment",
        &json!({ "environmentId": environment_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetEnvironment {environment_id} expected HTTP 200, got {status} ({}) \
         {body}",
        error_type(&body)
    );
    body["environment"].clone()
}

/// Drive one environment to `stage`, and assert it really reports `expected_state` there.
async fn environment_reaches(
    router: &Emulator,
    case: &str,
    environment_id: &str,
    stage: Stage,
    expected_state: &str,
) {
    match stage {
        Stage::Provisioning => hold_transitions(router),
        Stage::Live => settle(router),
        Stage::TearingDown => {
            settle(router);
            delete_environment(router, case, environment_id).await;
            hold_transitions(router);
        }
        Stage::Finished => {
            settle(router);
            delete_environment(router, case, environment_id).await;
            settle(router);
        }
    }
    let reported = fetched_environment(router, case, environment_id).await;
    assert_eq!(
        reported["environmentState"],
        json!(expected_state),
        "case {case:?}: expected the holder to be {expected_state} at {stage:?}, got {}",
        reported["environmentState"]
    );
}

/// A `CreateEnvironmentHost` request for one DNS hostname.
fn host_request(environment_id: &str, host_name: &str) -> Value {
    json!({
        "environmentId": environment_id,
        "host": {
            "hostName": host_name,
            "keyName": "evs-key",
            "instanceType": "i4i.metal",
        },
    })
}

/// Add one host to a deployed environment, failing the case if it is refused.
async fn add_host(router: &Emulator, case: &str, environment_id: &str, host_name: &str) {
    let (status, body) = call(router, "CreateEnvironmentHost", &host_request(environment_id, host_name))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: adding host {host_name:?} expected HTTP 200, got {status} ({}) {body}",
        error_type(&body)
    );
}

/// The `HostState` one host of an environment reports, as `ListEnvironmentHosts` reports
/// it.
async fn host_state(router: &Emulator, case: &str, environment_id: &str, host_name: &str) -> String {
    listed_hosts(router, case, environment_id)
        .await
        .iter()
        .find(|host| host["hostName"] == json!(host_name))
        .map(|host| host["hostState"].as_str().unwrap_or_default().to_string())
        .unwrap_or_else(|| panic!("case {case:?}: no host {host_name:?} in {environment_id}"))
}

/// Every host record one environment holds, as `ListEnvironmentHosts` reports them.
async fn listed_hosts(router: &Emulator, case: &str, environment_id: &str) -> Vec<Value> {
    let (status, body) = call(
        router,
        "ListEnvironmentHosts",
        &json!({ "environmentId": environment_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListEnvironmentHosts expected HTTP 200, got {status} ({}) {body}",
        error_type(&body)
    );
    body["environmentHosts"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no environmentHosts in {body}"))
        .clone()
}

/// Add one host and drive it to `stage`, then assert it reports `expected_state`.
async fn host_reaches(
    router: &Emulator,
    case: &str,
    environment_id: &str,
    host_name: &str,
    stage: Stage,
    expected_state: &str,
) {
    add_host(router, case, environment_id, host_name).await;
    match stage {
        Stage::Provisioning => hold_transitions(router),
        Stage::Live => settle(router),
        Stage::TearingDown => {
            settle(router);
            delete_host(router, case, environment_id, host_name).await;
            hold_transitions(router);
        }
        Stage::Finished => {
            settle(router);
            delete_host(router, case, environment_id, host_name).await;
            settle(router);
        }
    }
    let actual = host_state(router, case, environment_id, host_name).await;
    assert_eq!(
        actual, expected_state,
        "case {case:?}: expected host {host_name:?} to be {expected_state} at {stage:?}, got \
         {actual}"
    );
}

/// Accept the deletion of one host, failing the case if it is refused.
async fn delete_host(router: &Emulator, case: &str, environment_id: &str, host_name: &str) {
    let (status, body) = call(
        router,
        "DeleteEnvironmentHost",
        &json!({ "environmentId": environment_id, "hostName": host_name }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the delete of host {host_name:?} expected HTTP 200, got {status} ({}) \
         {body}",
        error_type(&body)
    );
}

/// A `CreateEnvironmentConnector` request.
fn connector_request(environment_id: &str, connector_type: &str, appliance_fqdn: &str) -> Value {
    json!({
        "environmentId": environment_id,
        "type": connector_type,
        "applianceFqdn": appliance_fqdn,
        "secretIdentifier": SECRET_IDENTIFIER,
    })
}

/// Every connector record one environment holds, as `ListEnvironmentConnectors` reports
/// them.
async fn listed_connectors(router: &Emulator, case: &str, environment_id: &str) -> Vec<Value> {
    let (status, body) = call(
        router,
        "ListEnvironmentConnectors",
        &json!({ "environmentId": environment_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListEnvironmentConnectors expected HTTP 200, got {status} ({}) {body}",
        error_type(&body)
    );
    body["connectors"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no connectors list in {body}"))
        .clone()
}

/// Drive one connector to `stage`, and assert it reports `expected_state` there.
async fn connector_reaches(
    router: &Emulator,
    case: &str,
    environment_id: &str,
    connector_id: &str,
    stage: Stage,
    expected_state: &str,
) {
    match stage {
        Stage::Provisioning => hold_transitions(router),
        Stage::Live => settle(router),
        Stage::TearingDown => {
            settle(router);
            delete_connector(router, case, environment_id, connector_id).await;
            hold_transitions(router);
        }
        Stage::Finished => {
            settle(router);
            delete_connector(router, case, environment_id, connector_id).await;
            settle(router);
        }
    }
    let actual = listed_connectors(router, case, environment_id)
        .await
        .iter()
        .find(|connector| connector["connectorId"] == json!(connector_id))
        .map(|connector| connector["state"].as_str().unwrap_or_default().to_string())
        .unwrap_or_else(|| panic!("case {case:?}: no connector {connector_id} in {environment_id}"));
    assert_eq!(
        actual, expected_state,
        "case {case:?}: expected connector {connector_id} to be {expected_state} at {stage:?}, \
         got {actual}"
    );
}

/// Accept the deletion of one connector, failing the case if it is refused.
async fn delete_connector(
    router: &Emulator,
    case: &str,
    environment_id: &str,
    connector_id: &str,
) {
    let (status, body) = call(
        router,
        "DeleteEnvironmentConnector",
        &json!({ "environmentId": environment_id, "connectorId": connector_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the delete of connector {connector_id} expected HTTP 200, got {status} \
         ({}) {body}",
        error_type(&body)
    );
}

/// The `result` of one check type an environment reports.
fn check_result(environment: &Value, check_type: &str) -> String {
    check_of(environment, check_type)["result"]
        .as_str()
        .unwrap_or("<no check>")
        .to_string()
}

/// Every stage, with the `EnvironmentState` an environment reports in it.
const ENVIRONMENT_STAGES: [(Stage, &str); 4] = [
    (Stage::Provisioning, "CREATING"),
    (Stage::Live, "CREATED"),
    (Stage::TearingDown, "DELETING"),
    (Stage::Finished, "DELETED"),
];

#[tokio::test]
async fn an_environment_holds_its_name_and_its_vpc_until_it_is_finished() {
    for (stage, state) in ENVIRONMENT_STAGES {
        let case = format!("an environment in {state}");
        let case = case.as_str();
        // A fresh store per row, so the holder is the only environment in it and "the name
        // and the VPC are free again" is exact.
        let router = emulator();
        // ONE request, sent twice: the second names the same `environmentName` and the same
        // `vpcId`, so what decides it is whether the holder still holds them. Its VLAN
        // blocks are shifted clear of the holder's, because the overlap rule is another
        // precondition and this row is not about it.
        let request = router.create_request(Some("held-name"));
        let mut second = request.clone();
        second["initialVlans"] = vlans_shifted(100);

        let holder = create_environment(&router, case, &request).await;
        environment_reaches(&router, case, &holder, stage, state).await;

        let (status, body) = call(&router, "CreateEnvironment", &second).await;
        if stage == Stage::Finished {
            assert_eq!(
                status, 200,
                "case {case:?}: a finished environment holds neither its name nor its VPC, got \
                 {status} ({}) {body}",
                error_type(&body)
            );
            let created = body["environment"]["environmentId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no environmentId in {body}"))
                .to_string();
            assert_ne!(
                created, holder,
                "case {case:?}: the second create must mint its own environment, got {created}"
            );
            // Both records are reported: the new one, and the finished one kept so a later
            // read still reports the end of its life.
            assert_eq!(
                environment_count(&router).await,
                2,
                "case {case:?}: expected the finished record beside the new environment"
            );
        } else {
            assert_aggregated_refusal(case, status, &body, &["environmentName", "vpcId"]);
            assert_eq!(
                environment_count(&router).await,
                1,
                "case {case:?}: a refused create must persist no environment"
            );
        }
    }
}

#[tokio::test]
async fn an_environment_carries_its_license_keys_until_it_is_finished() {
    for (stage, state) in ENVIRONMENT_STAGES {
        let case = format!("a carrier in {state}");
        let case = case.as_str();
        let router = emulator();
        // Both environments carry the SAME solution and vSAN keys, so what decides the
        // check of the second is whether the first is still a carrier of them.
        let keys = license_info("CARRY", "VSANK");
        let carrier = create_with(
            &router,
            case,
            "key-carrier",
            json!({ "licenseInfo": keys.clone() }),
        )
        .await;
        environment_reaches(&router, case, &carrier, stage, state).await;

        let subject = create_with(&router, case, "key-subject", json!({ "licenseInfo": keys })).await;
        // The environment whose checks are read has to be deployed for any check of it to
        // have run; the carrier's own transition is held, so this does not move it.
        settle(&router);
        let reported = fetched_environment(&router, case, &subject).await;
        let expected = if stage == Stage::Finished {
            evs_state::CHECK_PASSED
        } else {
            evs_state::CHECK_FAILED
        };
        let actual = check_result(&reported, evs_state::CHECK_TYPE_KEY_REUSE);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected KEY_REUSE {expected}, got {actual} in {}",
            reported["checks"]
        );
        // And the carrier is where the row put it throughout: the subject's create and the
        // read of its checks changed nothing about it.
        let carrier_record = fetched_environment(&router, case, &carrier).await;
        assert_eq!(
            carrier_record["environmentState"],
            json!(state),
            "case {case:?}: expected the carrier to stay {state}, got {}",
            carrier_record["environmentState"]
        );
    }
}

#[tokio::test]
async fn a_host_holds_its_dns_hostname_until_it_is_finished() {
    // The states a host reports in each stage, from the modelled `HostState`
    // (`smithy_query(query="shape",shape="HostState")`).
    for (stage, state) in [
        (Stage::Provisioning, "CREATING"),
        (Stage::Live, "CREATED"),
        (Stage::TearingDown, "DELETING"),
        (Stage::Finished, "DELETED"),
    ] {
        let case = format!("a host in {state}");
        let case = case.as_str();
        let router = emulator();
        // The holder of the name, and the environment the create under test addresses:
        // "DNS hostnames for hosts must be unique across Amazon EVS environments", so the
        // scope of the hold is every environment and not one.
        let holder = create_settled(&router, Some("hostname-holder")).await;
        let addressed = create_settled(&router, Some("hostname-taker")).await;
        host_reaches(&router, case, &holder, "esx-held", stage, state).await;

        let (status, body) = call(
            &router,
            "CreateEnvironmentHost",
            &host_request(&addressed, "esx-held"),
        )
        .await;
        if stage == Stage::Finished {
            assert_eq!(
                status, 200,
                "case {case:?}: a finished host holds its DNS hostname no longer, got {status} \
                 ({}) {body}",
                error_type(&body)
            );
            // Round trip: the host the create added is reported by its environment's own
            // lister, under the name the holder had released.
            let names: Vec<String> = listed_hosts(&router, case, &addressed)
                .await
                .iter()
                .filter_map(|host| host["hostName"].as_str().map(str::to_string))
                .collect();
            assert_eq!(
                names,
                vec!["esx-held".to_string()],
                "case {case:?}: expected the addressed environment to hold the new host"
            );
        } else {
            assert_aggregated_refusal(case, status, &body, &["host.hostName"]);
            assert!(
                listed_hosts(&router, case, &addressed).await.is_empty(),
                "case {case:?}: a refused create must add no host, got {:?}",
                listed_hosts(&router, case, &addressed).await
            );
        }
        // Either way the holder keeps its own record, in the state the row put it in.
        let held = host_state(&router, case, &holder, "esx-held").await;
        assert_eq!(
            held, state,
            "case {case:?}: expected the holder's host to stay {state}, got {held}"
        );
    }
}

/// One row of the deletion-gate table: the case, the hosts the environment holds — each
/// with the stage it is driven to and the `HostState` it reports there — and how many of
/// them still OCCUPY the environment.
type DeletionGateRow = (
    &'static str,
    Vec<(&'static str, Stage, &'static str)>,
    usize,
);

#[tokio::test]
async fn an_environment_is_enabled_for_deletion_once_its_hosts_are_finished() {
    // Each row: the case, the hosts the environment holds with the stage each is driven to,
    // and how many of them still OCCUPY it. The rows differ along the stage of a host and
    // along the number of hosts, because the count the refusal reports is of the hosts that
    // are not finished with — a finished record beside a live one is not one of them.
    let rows: Vec<DeletionGateRow> = vec![
        (
            "one host still being provisioned",
            vec![("esx-a", Stage::Provisioning, "CREATING")],
            1,
        ),
        (
            "one provisioned host",
            vec![("esx-a", Stage::Live, "CREATED")],
            1,
        ),
        (
            "one host still being torn down",
            vec![("esx-a", Stage::TearingDown, "DELETING")],
            1,
        ),
        (
            "one finished host",
            vec![("esx-a", Stage::Finished, "DELETED")],
            0,
        ),
        (
            "a finished host beside a provisioned one",
            vec![
                ("esx-a", Stage::Finished, "DELETED"),
                ("esx-b", Stage::Live, "CREATED"),
            ],
            1,
        ),
        (
            "two finished hosts",
            vec![
                ("esx-a", Stage::Finished, "DELETED"),
                ("esx-b", Stage::Finished, "DELETED"),
            ],
            0,
        ),
    ];

    for (case, hosts, occupying) in rows {
        let router = emulator();
        let environment = create_settled(&router, Some("deletion-gate")).await;
        for (host_name, stage, state) in &hosts {
            host_reaches(&router, case, &environment, host_name, *stage, state).await;
        }

        let (status, body) = call(
            &router,
            "DeleteEnvironment",
            &json!({ "environmentId": environment }),
        )
        .await;
        if occupying == 0 {
            assert_eq!(
                status, 200,
                "case {case:?}: an environment whose hosts are finished with is deletable, got \
                 {status} ({}) {body}",
                error_type(&body)
            );
            assert_eq!(
                body["environment"]["environmentState"],
                json!("DELETING"),
                "case {case:?}: the accepted delete reports the environment going away, got {}",
                body["environment"]["environmentState"]
            );
        } else {
            assert_aggregated_refusal(case, status, &body, &["environmentId"]);
            let message = body["fieldList"][0]["message"].as_str().unwrap_or_default();
            assert!(
                message.contains(&format!("{occupying} ESX host(s)")),
                "case {case:?}: expected the refusal to report {occupying} occupying host(s), \
                 got {message:?}"
            );
            // A refused delete changes nothing: the environment is still deployed and every
            // host is in the state the row put it in.
            let reported = fetched_environment(&router, case, &environment).await;
            assert_eq!(
                reported["environmentState"],
                json!("CREATED"),
                "case {case:?}: a refused delete must leave the environment deployed, got {}",
                reported["environmentState"]
            );
            for (host_name, _, state) in &hosts {
                let actual = host_state(&router, case, &environment, host_name).await;
                assert_eq!(
                    actual, *state,
                    "case {case:?}: a refused delete must leave host {host_name:?} {state}, got \
                     {actual}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_connector_holds_its_type_until_it_is_finished() {
    // The states a connector reports in each stage, from the modelled `ConnectorState`
    // (`smithy_query(query="shape",shape="ConnectorState")`).
    for (stage, state) in [
        (Stage::Provisioning, "CREATING"),
        (Stage::Live, "ACTIVE"),
        (Stage::TearingDown, "DELETING"),
        (Stage::Finished, "DELETED"),
    ] {
        let case = format!("a connector in {state}");
        let case = case.as_str();
        let router = emulator();
        let environment = create_settled(&router, Some("type-holder")).await;
        let holder = connector_in(&router, case, &environment, VCENTER).await;
        connector_reaches(&router, case, &environment, &holder, stage, state).await;

        // The second create names ANOTHER appliance, so a served one cannot be the
        // idempotent repeat of the stored record.
        let (status, body) = call(
            &router,
            "CreateEnvironmentConnector",
            &connector_request(&environment, VCENTER, OTHER_APPLIANCE_FQDN),
        )
        .await;
        if stage == Stage::Finished {
            assert_eq!(
                status, 200,
                "case {case:?}: a finished connector holds its type no longer, got {status} ({}) \
                 {body}",
                error_type(&body)
            );
            let created = body["connector"].clone();
            assert_ne!(
                created["connectorId"],
                json!(holder),
                "case {case:?}: the second create must mint its own connector, got {created}"
            );
            assert_eq!(
                created["state"],
                json!("CREATING"),
                "case {case:?}: a minted connector is being provisioned, got {created}"
            );
            assert_eq!(
                created["applianceFqdn"],
                json!(OTHER_APPLIANCE_FQDN),
                "case {case:?}: the new connector must carry the requested appliance, got \
                 {created}"
            );
        } else {
            assert_aggregated_refusal(case, status, &body, &["type"]);
            let message = body["fieldList"][0]["message"].as_str().unwrap_or_default();
            assert!(
                message.contains(&holder),
                "case {case:?}: expected the refusal to name the connector holding the type \
                 ({holder}), got {message:?}"
            );
            assert!(
                body["connector"].is_null(),
                "case {case:?}: a refused create reports no connector, got {body}"
            );
            // And it stored nothing: the environment holds the one record it held.
            let held = listed_connectors(&router, case, &environment).await;
            assert_eq!(
                held.len(),
                1,
                "case {case:?}: a refused create must store nothing, got {held:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_environment_that_is_finished_holds_no_connector_that_is_not() {
    // The terminal half of the same rule: an environment's deletion takes with it every
    // connector that belongs to it, whichever stage that connector was in when the
    // deletion was accepted — the one whose own move to ACTIVE was still owed as much as
    // the one that had reached it. And it takes no further connector on: a create
    // addressed to an environment whose deletion this service has already accepted is
    // refused (`tests/all/connector_create_in_deleting_environment.rs` owns that rule),
    // so there is no record that reaches the environment past that point.
    let case = "the connectors of an environment whose deletion was accepted";
    let router = emulator();
    let environment = create_settled(&router, Some("cascade-holder")).await;
    let live = connector_in(&router, case, &environment, VCENTER).await;
    settle(&router);
    // A second connector still being provisioned when the deletion arrives: the move to
    // ACTIVE the create owes it is held open, so the deletion is what takes it away.
    let provisioning = connector_in(&router, case, &environment, SDDC_MANAGER).await;
    hold_transitions(&router);
    delete_environment(&router, case, &environment).await;
    hold_transitions(&router);

    // No connector is taken on inside the window the accepted deletion opened, of a type
    // the environment holds no record of at all.
    let (status, body) = call(
        &router,
        "CreateEnvironmentConnector",
        &connector_request(&environment, OPERATIONS_MANAGER, OTHER_APPLIANCE_FQDN),
    )
    .await;
    assert_aggregated_refusal(case, status, &body, &["environmentId"]);
    assert!(
        body["connector"].is_null(),
        "case {case:?}: a refused create reports no connector, got {body}"
    );
    let held = listed_connectors(&router, case, &environment).await;
    assert_eq!(
        held.len(),
        2,
        "case {case:?}: a refused create must store nothing, got {held:?}"
    );

    settle_held_transitions(&router);
    let reported = fetched_environment(&router, case, &environment).await;
    assert_eq!(
        reported["environmentState"],
        json!("DELETED"),
        "case {case:?}: the environment settles to DELETED, got {}",
        reported["environmentState"]
    );

    // Read from the store: a DELETED environment is addressed by no list, and this is what
    // became of the records behind that refusal.
    let states: Vec<(String, String)> = {
        let store = evs_state::service_state(&*router.engine)
            .expect("the in-memory engine carries this service's store");
        let store = store.lock();
        store
            .environments
            .get(&environment)
            .unwrap_or_else(|| panic!("case {case:?}: the store holds {environment}"))
            .connectors
            .values()
            .map(|connector| (connector.connector_id.clone(), connector.state.clone()))
            .collect()
    };
    for (connector_id, state) in &states {
        assert_eq!(
            state, "DELETED",
            "case {case:?}: expected connector {connector_id} to be DELETED, got {state}"
        );
    }
    assert_eq!(
        states.len(),
        2,
        "case {case:?}: the environment holds exactly the connectors it held when its \
         deletion was accepted, got {states:?}"
    );
    for expected in [&live, &provisioning] {
        assert!(
            states.iter().any(|(connector_id, _)| connector_id == expected),
            "case {case:?}: expected the store to still hold the connector {expected}, got \
             {states:?}"
        );
    }
}

#[tokio::test]
async fn an_environment_holds_its_elastic_ip_allocation_until_its_deletion_is_accepted() {
    let case = "the holder is deployed";
    let router = emulator();
    let holder = create_public_hcx(&router, "eip-holder").await;
    let second = create_public_hcx(&router, "eip-second").await;
    // One Elastic IP allocation of the account, in Amazon EC2's own store.
    register_elastic_ip(&router.engine, "eipalloc-0123456789abcdef0", Some("198.51.100.9"));

    let associate = |environment_id: String| {
        let router = &router;
        async move {
            call(
                router,
                "AssociateEipToVlan",
                &json!({
                    "environmentId": environment_id,
                    "vlanName": "hcx",
                    "allocationId": "eipalloc-0123456789abcdef0",
                }),
            )
            .await
        }
    };

    let (status, body) = associate(holder.clone()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the first associate expected HTTP 200, got {status} ({}) {body}",
        error_type(&body)
    );

    // While the holder is deployed the allocation is consumed, so no other environment's
    // VLAN can take it.
    let (status, body) = associate(second.clone()).await;
    assert_aggregated_refusal(case, status, &body, &["allocationId"]);
    let message = body["fieldList"][0]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(&holder),
        "case {case:?}: expected the refusal to name the environment holding the allocation \
         ({holder}), got {message:?}"
    );
    assert!(
        hcx_vlan(&router, &second).await["eipAssociations"]
            .as_array()
            .is_none_or(|associations| associations.is_empty()),
        "case {case:?}: a refused associate must add no association to the second VLAN"
    );

    // The deletion is ACCEPTED, and the transition it owes is held open: what releases the
    // allocation is the VLAN subnet going away with the environment, which happens the
    // moment the deletion is accepted rather than when it comes due.
    let case = "the holder's deletion has been accepted";
    delete_environment(&router, case, &holder).await;
    hold_transitions(&router);
    let reported = fetched_environment(&router, case, &holder).await;
    assert_eq!(
        reported["environmentState"],
        json!("DELETING"),
        "case {case:?}: the holder must still be going away, got {}",
        reported["environmentState"]
    );

    let (status, body) = associate(second.clone()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the second environment's associate expected HTTP 200, got {status} ({}) \
         {body}",
        error_type(&body)
    );
    // Persisted: the second environment's own VLAN lister reports the association.
    let carried: Vec<String> = hcx_vlan(&router, &second).await["eipAssociations"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no eipAssociations in the second VLAN"))
        .iter()
        .filter_map(|association| association["allocationId"].as_str().map(str::to_string))
        .collect();
    assert_eq!(
        carried,
        vec!["eipalloc-0123456789abcdef0".to_string()],
        "case {case:?}: expected the second VLAN to carry the freed allocation"
    );
}
