// SPDX-License-Identifier: CC0-1.0

//! What a `CreateDomain` answer says about the configuration change it reports, driven over
//! the real wire path: a `restJson1` request through the multi-service router into the
//! mounted service, so what is asserted is what a client sees.
//!
//! ONE rule:
//!
//! > the `ConfigChangeStatus` a call reports for a configuration change is the status the
//! > service has that change in at the instant of the report: the `CreateDomain` that
//! > ACCEPTS the change establishing a domain has not begun applying it, so it reports that
//! > change accepted and not begun (`Pending`) — the same thing every read of a cluster that
//! > is not up yet reports — while a `CreateDomain` that resolves to a domain record the
//! > service ALREADY holds reports the change in flight on that record as one the service has
//! > taken up since (`Initializing`), and a change that is no longer waiting for a cluster is
//! > reported as that change itself has it: being applied to the running cluster
//! > (`ApplyingChanges`) or landed (`Completed`).
//!
//! The rows span what the rule generalises over. For the accepting half, what the create
//! CARRIES — which decides what the change is applying: nothing but the domain name, every
//! option container the baseline sends, a multi-node cluster on an EBS volume, and a
//! VPC-access placement. For the resolved half, the STATE the held record is in when a
//! repeat create resolves to it — still being provisioned, settled, and a further change in
//! flight on the running cluster — and the HISTORY the name carries, since a name whose
//! domain was deleted holds no record and a create of it accepts a change of its own again.
//!
//! The harness, the baseline create body, the in-flight hold and the settle poll come from
//! [`crate::domain_lifecycle`], and the smallest create body from
//! [`crate::successive_domain_transitions`]; this suite adds no second copy of any of them.

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::ops::types::CONFIG_CHANGE_STATUS_VALUES;
use service_com_amazonaws_opensearch_amazonopensearchservice::service::domain_configuration::{
    CONFIG_CHANGE_INITIALIZING, CONFIG_CHANGE_PENDING,
};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::{
    CONFIG_CHANGE_APPLYING_CHANGES, CONFIG_CHANGE_COMPLETED, DOMAIN_WORK,
};

use crate::domain_lifecycle::{
    baseline_create, hold_work, provisioning_in_flight, settled_domain, string_member, Emulator,
};
use crate::successive_domain_transitions::single_node_create;

/// One create a client makes: the name a failure reports it by, the domain it mints and the
/// `CreateDomain` body it sends.
struct Row {
    case: &'static str,
    domain: &'static str,
    body: Value,
}

/// The rows of the accepting half: what the create carries.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a create that names nothing but the domain",
            domain: "accepted-bare",
            body: json!({}),
        },
        Row {
            case: "a create carrying every option container",
            domain: "accepted-baseline",
            body: baseline_create("accepted-baseline"),
        },
        Row {
            case: "a multi-node cluster on an EBS volume",
            domain: "accepted-cluster",
            body: json!({
                "ClusterConfig": {
                    "InstanceType": "r6g.large.search",
                    "InstanceCount": 3,
                    "DedicatedMasterEnabled": true,
                    "DedicatedMasterType": "r6g.large.search",
                    "DedicatedMasterCount": 3,
                    "ZoneAwarenessEnabled": true,
                    "ZoneAwarenessConfig": { "AvailabilityZoneCount": 3 },
                },
                "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 20 },
            }),
        },
        Row {
            case: "a create placed inside a VPC",
            domain: "accepted-vpc",
            body: json!({
                "ClusterConfig": { "InstanceType": "t3.small.search", "InstanceCount": 1 },
                "VPCOptions": {
                    "SubnetIds": ["subnet-0e0e0000000000001"],
                    "SecurityGroupIds": ["sg-0e0e0000000000001"],
                },
            }),
        },
    ]
}

/// `CreateDomain` for a body under `domain`, asserting it was accepted, and the
/// `DomainStatus` it answered with.
async fn created(emulator: &Emulator, domain: &str, body: &Value, case: &str) -> Value {
    let mut request = body.clone();
    request["DomainName"] = json!(domain);
    let answer = emulator.create(request).await;
    assert_eq!(
        answer.status, 200,
        "case {case} (CreateDomain({domain:?})): expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["DomainStatus"].clone()
}

/// The change a `ChangeProgressDetails` names, as `(ChangeId, ConfigChangeStatus)`.
fn named_change(details: &Value, case: &str) -> (String, String) {
    (
        string_member(details, "ChangeId", case),
        string_member(details, "ConfigChangeStatus", case),
    )
}

/// The change the `DomainStatus` of a create answer names.
fn change_of(status: &Value, case: &str) -> (String, String) {
    named_change(&status["ChangeProgressDetails"], case)
}

/// RULE: the create that ACCEPTS the change establishing a domain reports it accepted and
/// not yet begun, whatever that create carries — and so does the read a client takes next.
#[tokio::test]
async fn a_create_reports_the_change_it_accepted_as_not_begun() {
    let emulator = Emulator::new();

    // The statuses the cases expect are `ConfigChangeStatus`'s own members, pinned once
    // against the value set the crate publishes for that enum, so a constant re-spelled in
    // the implementation cannot take an expectation below with it.
    for status in [
        CONFIG_CHANGE_PENDING,
        CONFIG_CHANGE_INITIALIZING,
        CONFIG_CHANGE_APPLYING_CHANGES,
        CONFIG_CHANGE_COMPLETED,
    ] {
        assert!(
            CONFIG_CHANGE_STATUS_VALUES.contains(&status),
            "case the modelled spellings: expected {status:?} among the modelled change \
             statuses {CONFIG_CHANGE_STATUS_VALUES:?}"
        );
    }

    for row in rows() {
        let case = row.case;
        let accepted = change_of(&created(&emulator, row.domain, &row.body, case).await, case);
        assert_eq!(
            accepted.1, CONFIG_CHANGE_PENDING,
            "case {case} (CreateDomain): the create accepted the change and has not begun \
             applying it, got {accepted:?}"
        );

        // The read a client takes next, with the record held resting in the state the create
        // left it in so the case is about the projection and not about how fast the host
        // runs: the SAME change, reported the same way.
        provisioning_in_flight(&emulator, row.domain);
        let described = emulator.describe(row.domain).await;
        assert_eq!(
            described.status, 200,
            "case {case} (DescribeDomain): expected 200, got {} with {:?}",
            described.status, described.body
        );
        let read = change_of(&described.body["DomainStatus"], case);
        assert_eq!(
            read, accepted,
            "case {case} (DescribeDomain): expected the change the create named, reported as \
             the create reported it, got {read:?}"
        );
    }
}

/// RULE (the other half): a create that resolves to a domain record the service already
/// holds reports the change in flight on that record as one it has taken up since, and a
/// change no longer waiting for a cluster as that change itself has it.
#[tokio::test]
async fn a_create_of_a_held_record_reports_the_change_it_found_on_it() {
    let emulator = Emulator::new();
    let domain = "resolved-create";

    // The record the repeat creates resolve to, and the change its own create accepted.
    let accepted = change_of(
        &created(&emulator, domain, &single_node_create(domain), "a first create").await,
        "a first create",
    );
    assert_eq!(
        accepted.1, CONFIG_CHANGE_PENDING,
        "case a first create: expected the change accepted and not begun, got {accepted:?}"
    );

    // Still being provisioned: the change the earlier call accepted has been taken up since.
    // Held resting in that state, so what the repeat reports is the projection rather than a
    // race with the clock.
    provisioning_in_flight(&emulator, domain);
    let case = "a repeat create while the domain is being provisioned";
    let repeated = change_of(
        &created(&emulator, domain, &single_node_create(domain), case).await,
        case,
    );
    assert_eq!(
        repeated,
        (accepted.0.clone(), CONFIG_CHANGE_INITIALIZING.to_string()),
        "case {case}: expected the change the first create accepted, taken up, got {repeated:?}"
    );

    // Settled: the same change has landed, and that is what the repeat reports — the
    // condition a client polls for, polled for rather than waited out.
    settled_domain(&emulator, domain).await;
    let case = "a repeat create once the domain has settled";
    let landed = change_of(
        &created(&emulator, domain, &single_node_create(domain), case).await,
        case,
    );
    assert_eq!(
        landed,
        (accepted.0.clone(), CONFIG_CHANGE_COMPLETED.to_string()),
        "case {case}: expected the change the first create accepted, landed, got {landed:?}"
    );

    // A further change, accepted on a cluster that is UP: it waits for nothing, so the repeat
    // create reports it being applied.
    let updated = emulator
        .update_config(
            domain,
            json!({ "SnapshotOptions": { "AutomatedSnapshotStartHour": 7 } }),
        )
        .await;
    assert_eq!(
        updated.status, 200,
        "case an update on the running cluster: expected 200 from UpdateDomainConfig, got {} \
         with {:?}",
        updated.status, updated.body
    );
    let in_flight = named_change(
        &updated.body["DomainConfig"]["ChangeProgressDetails"],
        "an update on the running cluster",
    );
    hold_work(&emulator, domain, DOMAIN_WORK);
    let case = "a repeat create while a further change is in flight";
    let applying = change_of(
        &created(&emulator, domain, &single_node_create(domain), case).await,
        case,
    );
    assert_eq!(
        applying,
        (in_flight.0.clone(), CONFIG_CHANGE_APPLYING_CHANGES.to_string()),
        "case {case}: expected the change the update accepted, being applied, got {applying:?}"
    );

    // And a name whose domain was deleted holds no record: the create of it ACCEPTS a change
    // of its own again, reported as such.
    settled_domain(&emulator, domain).await;
    let deleted = emulator.delete(domain).await;
    assert_eq!(
        deleted.status, 200,
        "case a delete of the domain: expected 200, got {} with {:?}",
        deleted.status, deleted.body
    );
    let case = "a create of a name whose domain was deleted";
    let again = change_of(
        &created(&emulator, domain, &single_node_create(domain), case).await,
        case,
    );
    assert_eq!(
        again.1, CONFIG_CHANGE_PENDING,
        "case {case}: expected the change accepted and not begun, got {again:?}"
    );
    assert_ne!(
        again.0, accepted.0,
        "case {case}: expected a change of its own, got the first create's {:?}",
        accepted.0
    );
}
