// SPDX-License-Identifier: CC0-1.0

//! What a client that WAITS for a domain it just created observes on each call it takes,
//! driven over the real wire path: a `restJson1` request through the multi-service router into
//! the mounted service, so what is asserted is what a polling client sees.
//!
//! ONE rule:
//!
//! > a domain this control plane answers in a non-terminal status rests in that status until
//! > the span the clock owes its provisioning has passed, so the call a client takes NEXT
//! > still reports the domain being created — `Processing` with the `Creating` status and no
//! > address published, on the single reader and on the batch one — and the first call past
//! > that span reports the provisioned domain, on every reader of it and on every later read.
//!
//! Work on a domain that already EXISTS is the same rule on its own window: a client that
//! changes a domain it already holds is told the change is in flight and comes back for it,
//! which the last case here pins by asserting that an update's change is still in flight on
//! the call after it — the window itself, and the states it keeps observable, being
//! [`super::successive_domain_transitions`]' and [`super::domain_activity_gates`]' axis.
//! WHAT a domain being provisioned answers each reader of it while it rests there is
//! [`super::provisioning_is_observable_after_a_create`]'s.
//!
//! The rows span what the rule generalises over — what the create CARRIES: nothing at all,
//! every option container the baseline sends, a cluster of several nodes with dedicated
//! masters, a domain placed in a VPC, and a legacy Elasticsearch engine — because the span the
//! clock owes a create is a property of the create and not of the configuration it names.
//! Nothing here sleeps for a span or asserts on how long one took: the look taken after the
//! create is the ONE look a client's first poll would take, inside the span the service
//! itself records for a domain's provisioning (`DOMAIN_PROVISIONING`, seconds) — which is
//! what a create and one read per reader have to land inside for the first case to hold —
//! and the wait for the provisioned domain polls the CONDITION
//! ([`super::domain_lifecycle::settled_domain`]) until it holds, so no assertion depends on
//! how long the host took to get there.
//!
//! The harness comes from [`super::domain_lifecycle`] and the node census from
//! [`super::domain_nodes`]; this suite adds no second copy of either.

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::{
    CONFIG_CHANGE_COMPLETED, OPTION_STATE_ACTIVE, PROCESSING_STATUS_ACTIVE,
    PROCESSING_STATUS_CREATING, PROCESSING_STATUS_MODIFYING,
};

use super::domain_lifecycle::{baseline_create, settled_domain, string_member, Emulator, PREFIX};
use super::domain_nodes::describe_nodes;

/// One create a client makes: the name a failure reports it by, the domain it mints and the
/// `CreateDomain` body it sends.
struct Row {
    case: &'static str,
    domain: &'static str,
    body: Value,
}

/// The rows: what the create carries, which is what the rule generalises over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a create that names nothing but the domain",
            domain: "ready-bare",
            body: json!({}),
        },
        Row {
            case: "a create carrying every option container",
            domain: "ready-baseline",
            body: baseline_create("ready-baseline"),
        },
        Row {
            case: "a cluster of several nodes with dedicated masters",
            domain: "ready-cluster",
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
            case: "a domain placed in a VPC",
            domain: "ready-in-a-vpc",
            body: json!({
                "ClusterConfig": { "InstanceType": "t3.small.search", "InstanceCount": 1 },
                "VPCOptions": {
                    "SubnetIds": ["subnet-0123456789abcdef0"],
                    "SecurityGroupIds": ["sg-0123456789abcdef0"],
                },
            }),
        },
        Row {
            case: "a legacy Elasticsearch domain",
            domain: "ready-elasticsearch",
            body: json!({
                "EngineVersion": "Elasticsearch_7.10",
                "ClusterConfig": { "InstanceType": "t3.small.search", "InstanceCount": 1 },
            }),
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

/// What a readiness poll reads off a `DomainStatus`: the pair `Created && !Processing` a
/// client waits for, the processing status it watches, and whether an address is published.
#[derive(Debug, PartialEq, Eq)]
struct Readiness {
    created: Option<bool>,
    processing: Option<bool>,
    processing_status: Option<String>,
    endpoint_published: bool,
}

/// The readiness a `DomainStatus` reports.
fn readiness(status: &Value) -> Readiness {
    Readiness {
        created: status["Created"].as_bool(),
        processing: status["Processing"].as_bool(),
        processing_status: status["DomainProcessingStatus"].as_str().map(str::to_string),
        endpoint_published: status["Endpoint"]
            .as_str()
            .is_some_and(|address| !address.is_empty())
            || status["Endpoints"].as_object().is_some_and(|hosts| !hosts.is_empty()),
    }
}

/// The readiness `DescribeDomain` reports for `domain` — ONE look, the one a client's first
/// poll takes.
async fn described(emulator: &Emulator, domain: &str, case: &str) -> Readiness {
    let answer = emulator.describe(domain).await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected 200 from DescribeDomain, got {} with {:?}",
        answer.status, answer.body
    );
    readiness(&answer.body["DomainStatus"])
}

/// The readiness `DescribeDomains` reports for `domain`, so the batch reader is held to the
/// same rule as the single one.
async fn batched(emulator: &Emulator, domain: &str, case: &str) -> Readiness {
    let answer = emulator
        .call(
            "POST",
            &format!("{PREFIX}/opensearch/domain-info"),
            Some(json!({ "DomainNames": [domain] })),
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected 200 from DescribeDomains, got {} with {:?}",
        answer.status, answer.body
    );
    readiness(&answer.body["DomainStatusList"][0])
}

/// The readiness a domain still being provisioned reports: created, work in flight, the
/// `Creating` status and no address published — what a client's wait is told to come back for.
fn provisioning() -> Readiness {
    Readiness {
        created: Some(true),
        processing: Some(true),
        processing_status: Some(PROCESSING_STATUS_CREATING.to_string()),
        endpoint_published: false,
    }
}

/// The readiness a provisioned domain reports: created, nothing in flight, `Active`, and an
/// address published — what a client's wait converges on.
fn provisioned() -> Readiness {
    Readiness {
        created: Some(true),
        processing: Some(false),
        processing_status: Some(PROCESSING_STATUS_ACTIVE.to_string()),
        endpoint_published: true,
    }
}

/// RULE: the create answers the status its provisioning rests in, the call a client takes next
/// reports that same provisioning still in flight, and the domain reports itself provisioned
/// once the span the clock owes it has passed — on the single reader and on the batch one, and
/// on every later read.
#[tokio::test]
async fn a_create_rests_in_its_provisioning_until_the_clock_owes_the_cluster() {
    let emulator = Emulator::new();

    for row in rows() {
        let case = row.case;
        let created = created(&emulator, &row).await;

        // The create's own answer is where the transient status is published: the domain
        // exists and the service is provisioning it.
        assert_eq!(
            (
                created["Created"].as_bool(),
                created["Processing"].as_bool(),
                created["DomainProcessingStatus"].as_str(),
            ),
            (Some(true), Some(true), Some(PROCESSING_STATUS_CREATING)),
            "case {case}: the create answers the status its provisioning rests in, got {created:?}"
        );

        // The ONE look a client's first poll takes still reports the provisioning in flight,
        // whichever reader takes it: the span the clock owes it has not passed, so the
        // client is told to come back — and no address is published for a cluster that is
        // not up.
        for (reader, read) in [
            ("DescribeDomain", described(&emulator, row.domain, case).await),
            ("DescribeDomains", batched(&emulator, row.domain, case).await),
        ] {
            assert_eq!(
                read,
                provisioning(),
                "case {case} ({reader}): the call after the create reports the provisioning \
                 still in flight, got {read:?}"
            );
        }

        // The CONDITION a client waits for, polled until it holds rather than waited out.
        settled_domain(&emulator, row.domain).await;

        // Once it holds, every reader reports the provisioned domain...
        for (reader, read) in [
            ("DescribeDomain", described(&emulator, row.domain, case).await),
            ("DescribeDomains", batched(&emulator, row.domain, case).await),
        ] {
            assert_eq!(
                read,
                provisioned(),
                "case {case} ({reader}): the call past the span reports the provisioned domain, \
                 got {read:?}"
            );
        }

        // ... and it stays provisioned: a later read reports the same domain.
        let again = described(&emulator, row.domain, case).await;
        assert_eq!(
            again,
            provisioned(),
            "case {case}: a later read reports the same provisioned domain, got {again:?}"
        );

        // The change the create was applying has landed with the provisioning, and every
        // option it set is live rather than being applied.
        let config = emulator.describe_config(row.domain).await;
        let config = &config.body["DomainConfig"];
        assert_eq!(
            config["ChangeProgressDetails"]["ConfigChangeStatus"].as_str(),
            Some(CONFIG_CHANGE_COMPLETED),
            "case {case}: the change the create started lands with the provisioning, got {:?}",
            config["ChangeProgressDetails"]
        );
        assert_eq!(
            config["ClusterConfig"]["Status"]["State"].as_str(),
            Some(OPTION_STATE_ACTIVE),
            "case {case}: the options the create set are live, got {:?}",
            config["ClusterConfig"]["Status"]
        );
    }
}

/// RULE, continued: every call a provisioned domain gates is served once a client's wait has
/// converged — the node census it has nodes for, the health of a running cluster, and a
/// further change, which a domain with work in flight refuses — while the change THAT call
/// starts is in flight on the call after it, because work on a domain that already exists is
/// owed the same window.
#[tokio::test]
async fn the_calls_a_provisioned_domain_gates_are_served_once_the_wait_converges() {
    let emulator = Emulator::new();

    for row in rows() {
        let case = row.case;
        created(&emulator, &row).await;
        // The condition those calls are gated on, polled for rather than waited out.
        settled_domain(&emulator, row.domain).await;

        // The nodes exist, so the census is served rather than refused for a cluster that is
        // not up — what it REPORTS is [`super::domain_nodes`]' own axis.
        let nodes = describe_nodes(&emulator, row.domain).await;
        assert_eq!(
            nodes.status, 200,
            "case {case}: expected the node census to be served once the wait converged, \
             got {} with {:?}",
            nodes.status, nodes.body
        );
        assert!(
            nodes.body["DomainNodesStatusList"].is_array(),
            "case {case}: expected the census of a provisioned domain, got {:?}",
            nodes.body
        );
        // A create that named a cluster has those nodes behind the census; one that named
        // none provisions no instance to report, and the census of it is the empty list
        // rather than a refusal.
        if row.body["ClusterConfig"]["InstanceCount"].is_number() {
            assert!(
                nodes.body["DomainNodesStatusList"]
                    .as_array()
                    .is_some_and(|list| !list.is_empty()),
                "case {case}: expected the census to publish the nodes the create \
                 provisioned, got {:?}",
                nodes.body
            );
        }

        // The health of a RUNNING cluster is observable, which a domain whose cluster is not
        // up withholds.
        let health = emulator
            .call(
                "GET",
                &format!("{PREFIX}/opensearch/domain/{}/health", row.domain),
                None,
            )
            .await;
        assert_eq!(
            health.status, 200,
            "case {case}: expected 200 from DescribeDomainHealth, got {} with {:?}",
            health.status, health.body
        );
        assert_eq!(
            string_member(&health.body, "DomainState", case),
            PROCESSING_STATUS_ACTIVE,
            "case {case}: expected the health of a provisioned domain, got {:?}",
            health.body
        );

        // And a further change is accepted rather than refused for work in flight.
        let updated = emulator
            .update_config(
                row.domain,
                json!({ "SnapshotOptions": { "AutomatedSnapshotStartHour": 7 } }),
            )
            .await;
        assert_eq!(
            updated.status, 200,
            "case {case}: expected the settled domain to be served a further change, got \
             {} with {:?}",
            updated.status, updated.body
        );

        // The other side of the rule: the window work on an EXISTING domain is owed stays open
        // past the call that started it, so the change above is still in flight on the next
        // call — which is what tells a client to come back for it.
        let in_flight = described(&emulator, row.domain, case).await;
        assert_eq!(
            (
                in_flight.processing,
                in_flight.processing_status.as_deref(),
            ),
            (Some(true), Some(PROCESSING_STATUS_MODIFYING)),
            "case {case}: a change to a domain that exists is reported in flight on the call \
             after it, got {in_flight:?}"
        );
    }
}
