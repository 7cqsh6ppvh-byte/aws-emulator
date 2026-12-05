// SPDX-License-Identifier: CC0-1.0

//! What the `ConfigChangeStatus` of a configuration change is when the call that ACCEPTED
//! that change reports it, and when a later `CreateDomain` of the same name reports it,
//! driven over the real wire path: a `restJson1` request through the multi-service router
//! into the mounted service, so what is asserted is what a client sees.
//!
//! ONE rule:
//!
//! > the status a configuration change is reported in is the status the service has it in at
//! > the instant of the report, so the `CreateDomain` that ACCEPTS the change establishing a
//! > domain reports it accepted and not yet begun (`Pending`) — which is what every read
//! > taken afterwards of a domain whose cluster is not up yet reports too — while a
//! > `CreateDomain` that resolves to a domain record the service ALREADY holds reports the
//! > change in flight on that record as one the service has since taken up
//! > (`Initializing`); and a change accepted on a cluster that is already running, which
//! > nothing has to wait for, is reported as being applied (`ApplyingChanges`) by the call
//! > that accepts it and by every read alike, until the clock lands it (`Completed`).
//!
//! The rows span what the rule generalises over and what it must not depend on: what the
//! create CARRIES, which decides which options the change is applying — nothing but the
//! domain name, every option container the baseline sends, and a multi-node cluster on an
//! EBS volume — and the FORM of the name it carries, at both bounds `DomainName` allows
//! (`@length(min: 3, max: 28)`).
//!
//! The axis that is new here is WHO is reporting one change: the suites beside this one pin
//! what a read of a domain being provisioned answers
//! ([`crate::provisioning_is_observable_after_a_create`]), that every read path answers the
//! same ([`crate::change_progress`]) and the single span each call owes
//! ([`crate::successive_domain_transitions`]); none of them holds the accepting call's own
//! answer against the reads that follow it.
//!
//! The harness, the baseline create body, the in-flight hold and the settle poll come from
//! [`crate::domain_lifecycle`], the batch read from [`crate::domain_batch_describe`] and the
//! change-progress read from [`crate::change_progress`]; this suite adds no second copy of
//! any of them.

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::ops::types::CONFIG_CHANGE_STATUS_VALUES;
use service_com_amazonaws_opensearch_amazonopensearchservice::service::domain_configuration::{
    CONFIG_CHANGE_INITIALIZING, CONFIG_CHANGE_PENDING,
};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::{
    CONFIG_CHANGE_APPLYING_CHANGES, CONFIG_CHANGE_COMPLETED, DOMAIN_WORK,
};

use crate::change_progress::progress_status;
use crate::domain_batch_describe::describe_domains;
use crate::domain_lifecycle::{
    baseline_create, hold_work, settled_domain, string_member, Emulator,
};
use crate::successive_domain_transitions::{single_node_create, INSTANCE_TYPE};

/// One create a client makes: the name a failure reports it by, the domain it mints and the
/// `CreateDomain` body it sends.
struct Row {
    case: &'static str,
    domain: &'static str,
    body: Value,
}

/// The rows: what the create carries — which options the change it starts is applying — and
/// the form of the name it carries, at both bounds `DomainName` allows.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a create that names nothing but the domain",
            domain: "taken-up-bare",
            body: json!({}),
        },
        Row {
            case: "a create carrying every option container",
            domain: "taken-up-baseline",
            body: baseline_create("taken-up-baseline"),
        },
        Row {
            case: "a multi-node cluster on an EBS volume",
            domain: "taken-up-cluster",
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
            // `DomainName` is `@length(min: 3, max: 28)` with `@pattern("^[a-z][a-z0-9\-]+$")`
            // (`smithy_query(query="operation", operation="CreateDomain")`), so these two rows
            // sit at its bounds: the status of a change says nothing about the name it is on.
            case: "the shortest name the operation allows",
            domain: "abc",
            body: json!({}),
        },
        Row {
            case: "the longest name the operation allows",
            domain: "taken-up-longest-domain-name",
            body: json!({}),
        },
    ]
}

/// `CreateDomain` for a row, asserting it was accepted, and the `DomainStatus` it answered.
async fn created(emulator: &Emulator, row: &Row) -> Value {
    let mut body = row.body.clone();
    body["DomainName"] = json!(row.domain);
    let answer = emulator.create(body).await;
    assert_eq!(
        answer.status, 200,
        "case {}: expected 200 from CreateDomain, got {} with {:?}",
        row.case, answer.status, answer.body
    );
    answer.body["DomainStatus"].clone()
}

/// The change a `ChangeProgressDetails` (or a `ChangeProgressStatusDetails`) names, as
/// `(ChangeId, ConfigChangeStatus)`.
fn named_change(details: &Value, case: &str) -> (String, String) {
    (
        string_member(details, "ChangeId", case),
        string_member(details, "ConfigChangeStatus", case),
    )
}

/// What every path that REPORTS a domain's change says about it, each tagged with the
/// operation that said it.
async fn change_as_every_read_reports_it(
    emulator: &Emulator,
    domain: &str,
    case: &str,
) -> Vec<(&'static str, (String, String))> {
    let described = emulator.describe(domain).await;
    let listed = describe_domains(emulator, &[domain]).await;
    let configured = emulator.describe_config(domain).await;
    for (reader, answer) in [
        ("DescribeDomain", &described),
        ("DescribeDomains", &listed),
        ("DescribeDomainConfig", &configured),
    ] {
        assert_eq!(
            answer.status, 200,
            "case {case} ({reader}): expected 200, got {} with {:?}",
            answer.status, answer.body
        );
    }
    let progress = progress_status(emulator, domain, None).await;
    vec![
        (
            "DescribeDomain",
            named_change(
                &described.body["DomainStatus"]["ChangeProgressDetails"],
                case,
            ),
        ),
        (
            "DescribeDomains",
            named_change(
                &listed.body["DomainStatusList"][0]["ChangeProgressDetails"],
                case,
            ),
        ),
        (
            "DescribeDomainConfig",
            named_change(
                &configured.body["DomainConfig"]["ChangeProgressDetails"],
                case,
            ),
        ),
        (
            "DescribeDomainChangeProgress",
            named_change(&progress, case),
        ),
    ]
}

/// RULE: the `CreateDomain` that accepts the change establishing a domain reports it
/// accepted and not yet begun, every read taken afterwards finds that same change waiting
/// for the cluster that is not up yet, and a repeat of the create — which accepts nothing,
/// because the service already holds the record — reports that change as one it has since
/// taken up: one change, reported by whoever is reporting.
#[tokio::test]
async fn the_create_reports_the_change_it_accepted() {
    let emulator = Emulator::new();

    // The two statuses the rows expect are `ConfigChangeStatus`'s own members, pinned here
    // once against the value set the crate publishes for that enum, so a constant re-spelled
    // in the implementation cannot take an expectation below with it.
    for status in [CONFIG_CHANGE_INITIALIZING, CONFIG_CHANGE_PENDING] {
        assert!(
            CONFIG_CHANGE_STATUS_VALUES.contains(&status),
            "case the modelled spellings: expected {status:?} among the modelled change \
             statuses {CONFIG_CHANGE_STATUS_VALUES:?}"
        );
    }

    for row in rows() {
        let case = row.case;

        // The create: the change it accepted has been accepted and not begun.
        let accepted = named_change(&created(&emulator, &row).await["ChangeProgressDetails"], case);
        assert_eq!(
            accepted.1, CONFIG_CHANGE_PENDING,
            "case {case} (CreateDomain): the create reports the change it accepted, got \
             {accepted:?}"
        );

        // The reads taken afterwards, with the record held resting in the state the create
        // left it in so the case is about the projection and not about how fast the host
        // runs: the SAME change, waiting for the cluster it will be applied to.
        hold_work(&emulator, row.domain, DOMAIN_WORK);
        for (reader, reported) in change_as_every_read_reports_it(&emulator, row.domain, case).await
        {
            assert_eq!(
                reported,
                (accepted.0.clone(), CONFIG_CHANGE_PENDING.to_string()),
                "case {case} ({reader}): expected the change the create named, waiting for the \
                 cluster, got {reported:?}"
            );
        }

        // A repeat of the create mints no second domain and moves nothing: it resolves to the
        // record the service already holds, and reports the one change the first create named
        // as a change the service has taken up since it accepted it. The in-flight state is
        // re-armed first, so what the repeat reports is the change still waiting for its
        // cluster rather than a race with the clock.
        hold_work(&emulator, row.domain, DOMAIN_WORK);
        let repeated = named_change(&created(&emulator, &row).await["ChangeProgressDetails"], case);
        assert_eq!(
            repeated,
            (accepted.0.clone(), CONFIG_CHANGE_INITIALIZING.to_string()),
            "case {case} (CreateDomain, repeated): expected the change the first create named, \
             taken up, got {repeated:?}"
        );

        // And once the span the clock owes the provisioning has passed, the change the create
        // named has landed — read after the condition a client polls for has held.
        let settled = named_change(
            &settled_domain(&emulator, row.domain).await["ChangeProgressDetails"],
            case,
        );
        assert_eq!(
            settled,
            (accepted.0.clone(), CONFIG_CHANGE_COMPLETED.to_string()),
            "case {case} (settled): expected the change the create named, landed, got {settled:?}"
        );
    }
}

/// RULE, the other half: a change accepted on a cluster that is already running is waiting
/// for nothing, so the call that accepts it and every read after it report it as being
/// applied — which is what the status of a change says, whoever reports it.
#[tokio::test]
async fn a_change_on_a_running_cluster_is_reported_as_being_applied() {
    let emulator = Emulator::new();
    let domain = "applied-on-a-running-cluster";

    let created = emulator.create(single_node_create(domain)).await;
    assert_eq!(
        created.status, 200,
        "case CreateDomain({domain:?}): expected 200, got {} with {:?}",
        created.status, created.body
    );
    // The CONDITION the change below needs: a provisioned cluster, polled for rather than
    // waited out.
    settled_domain(&emulator, domain).await;

    // The rows: an update that reshapes the cluster (a change the service deploys) and one
    // that only moves a dynamic setting, each on the configuration the one before it left.
    for (case, update) in [
        (
            "an update that scales the data nodes out",
            json!({
                "ClusterConfig": {
                    "InstanceType": INSTANCE_TYPE,
                    "InstanceCount": 2,
                    "DedicatedMasterEnabled": false,
                    "ZoneAwarenessEnabled": false,
                },
            }),
        ),
        (
            "an update that moves the automated snapshot hour",
            json!({ "SnapshotOptions": { "AutomatedSnapshotStartHour": 9 } }),
        ),
    ] {
        let answer = emulator.update_config(domain, update).await;
        assert_eq!(
            answer.status, 200,
            "case {case}: expected 200 from UpdateDomainConfig, got {} with {:?}",
            answer.status, answer.body
        );
        let accepted = named_change(
            &answer.body["DomainConfig"]["ChangeProgressDetails"],
            case,
        );
        assert_eq!(
            accepted.1, CONFIG_CHANGE_APPLYING_CHANGES,
            "case {case} (UpdateDomainConfig): a change on a running cluster is being applied, \
             got {accepted:?}"
        );

        // Held resting in flight, so what every reader answers is the projection rather than a
        // race with the clock — and it answers exactly what the accepting call answered.
        hold_work(&emulator, domain, DOMAIN_WORK);
        for (reader, reported) in change_as_every_read_reports_it(&emulator, domain, case).await {
            assert_eq!(
                reported, accepted,
                "case {case} ({reader}): expected the change the update named, being applied, \
                 got {reported:?}"
            );
        }

        let settled = named_change(
            &settled_domain(&emulator, domain).await["ChangeProgressDetails"],
            case,
        );
        assert_eq!(
            settled,
            (accepted.0.clone(), CONFIG_CHANGE_COMPLETED.to_string()),
            "case {case} (settled): expected the change the update named, landed, got {settled:?}"
        );
    }
}
