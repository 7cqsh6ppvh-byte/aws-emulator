// SPDX-License-Identifier: CC0-1.0

//! What this control plane answers about a domain whose PROVISIONING is still in flight,
//! driven over the real wire path: a `restJson1` request through the multi-service router
//! into the mounted service, so what is asserted is what a client sees.
//!
//! ONE rule:
//!
//! > a configuration change this service accepts is applied over the span the clock owes it
//! > rather than within the call that accepted it, so while that span is open every read the
//! > service answers out of the in-progress projection says so — the domain is `Processing`
//! > under the `Creating` status with no address published, the change is reported in the
//! > pre-terminal `ConfigChangeStatus` of a change waiting for the cluster it will be applied
//! > to (`Pending`, which is what a READ of the domain reports, the call that started the
//! > provisioning reporting that change as the one it is taking up, `Initializing`) with its
//! > properties PENDING and nothing completed,
//! > the properties being modified are enumerated, the per-option status of each option being
//! > applied is `Processing`, a cluster that is not up yet has no health or node census to
//! > report, and a second change is refused — and each of those reads reports the settled
//! > configuration once the span has passed.
//!
//! The first case pins the SPAN: the look a client's first poll takes, one round trip after
//! the create, still reports the domain being created. It is the ONE case here whose look is
//! not held in place, so it is kept to the fewest round trips that can state the rule — one
//! create body, the create's own answer and one read, inside the span the service itself
//! records for a domain's provisioning (`DOMAIN_PROVISIONING`, seconds) — which is the only
//! way to assert that the span is not zero; it sleeps for nothing and asserts on no elapsed
//! time. The second case pins what each READER answers while the domain rests there, over
//! every row, with the record held in that state
//! ([`super::domain_lifecycle::provisioning_in_flight`]) so that half is about the projection
//! alone and not about how fast the host runs; the settled half of every row is read after
//! the condition a client polls for has held ([`super::domain_lifecycle::settled_domain`]).
//!
//! The rows span what the rule generalises over — what the create CARRIES, which decides
//! which options the change is applying: nothing but the domain name, every option container
//! the baseline sends, and a multi-node cluster with dedicated masters on an EBS volume.
//!
//! The harness comes from [`super::domain_lifecycle`], the change-progress read from
//! [`super::change_progress`] and the node census from [`super::domain_nodes`]; this suite
//! adds no second copy of any of them.

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::service::domain_configuration::{
    CHANGE_STATUS_PENDING, CONFIG_CHANGE_INITIALIZING, CONFIG_CHANGE_PENDING,
};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::{
    change_already_in_progress, CHANGE_STATUS_COMPLETED, CONFIG_CHANGE_COMPLETED,
    INITIATED_BY_CUSTOMER, NODE_INFORMATION_UNAVAILABLE, OPTION_STATE_ACTIVE,
    OPTION_STATE_PROCESSING, PROCESSING_STATUS_ACTIVE, PROCESSING_STATUS_CREATING,
};

use super::change_progress::{progress_status, string_list};
use super::domain_lifecycle::{
    baseline_create, error_code, provisioning_in_flight, settled_domain, string_member, Emulator,
    PREFIX,
};
use super::domain_nodes::describe_nodes;

/// The value every count member of `DescribeDomainHealth` documents for information the
/// service cannot fetch — `NumberOfShards`/`NumberOfNodes`/`NumberOfAZs` are each
/// `@pattern ^((\d+)|(NotAvailable))$` — and the `NotAvailable` value of `DomainState` and
/// `DomainHealth`.
const NOT_AVAILABLE: &str = "NotAvailable";

/// `DomainState`'s `Processing`: "the domain has updates in progress".
const DOMAIN_STATE_PROCESSING: &str = "Processing";

/// `DomainHealth`'s `Green`: "all primary shards and their replicas are allocated to nodes" —
/// what a cluster that IS up and holds no unassigned shard reports.
const CLUSTER_HEALTH_GREEN: &str = "Green";

/// The option containers the service provisions EVERY domain with, whatever the create
/// carried: the cluster it runs it on, the engine version it runs and the policy of the
/// endpoint it publishes. `DomainConfig`'s own member names
/// (`smithy_query(query="shape",shape="com.amazonaws.opensearch#DomainConfig")`).
const PROVISIONED_CONTAINERS: [&str; 3] = ["ClusterConfig", "EngineVersion", "DomainEndpointOptions"];

/// One create a client makes: the name a failure reports it by, the domain it mints, the
/// `CreateDomain` body it sends, and the option containers that body NAMES — every one of
/// which the change the create starts is applying.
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
            domain: "creating-bare",
            body: json!({}),
        },
        Row {
            case: "a create carrying every option container",
            domain: "creating-baseline",
            body: baseline_create("creating-baseline"),
        },
        Row {
            case: "a multi-node cluster with dedicated masters",
            domain: "creating-cluster",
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
    ]
}

/// The option containers one row's change is applying: the ones its create NAMED, beside the
/// ones the service provisions every domain with. Read off the row's own body, so a row
/// cannot claim a container it does not send.
fn applied_containers(row: &Row) -> Vec<String> {
    let mut containers: Vec<String> = PROVISIONED_CONTAINERS
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    if let Some(members) = row.body.as_object() {
        for member in members.keys() {
            if member != "DomainName" && !containers.iter().any(|held| held == member) {
                containers.push(member.clone());
            }
        }
    }
    containers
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

/// What a `DomainStatus` says about the change in flight on the domain: the processing
/// status, whether work is in flight, the status of that change, whether an address is
/// published, and how many properties are being modified.
#[derive(Debug, PartialEq, Eq)]
struct Reported {
    processing: Option<bool>,
    processing_status: Option<String>,
    config_change_status: Option<String>,
    endpoint_published: bool,
    modifying_properties: bool,
}

/// The [`Reported`] view of a `DomainStatus`.
fn reported(status: &Value) -> Reported {
    Reported {
        processing: status["Processing"].as_bool(),
        processing_status: status["DomainProcessingStatus"].as_str().map(str::to_string),
        config_change_status: status["ChangeProgressDetails"]["ConfigChangeStatus"]
            .as_str()
            .map(str::to_string),
        endpoint_published: status["Endpoint"]
            .as_str()
            .is_some_and(|address| !address.is_empty())
            || status["Endpoints"]
                .as_object()
                .is_some_and(|hosts| !hosts.is_empty()),
        modifying_properties: status["ModifyingProperties"]
            .as_array()
            .is_some_and(|list| !list.is_empty()),
    }
}

/// What a READ taken while a domain's provisioning is in flight reports: work in flight under
/// the `Creating` status, its change accepted and waiting for the cluster, no address
/// published for a cluster that is not up, and the properties it is establishing enumerated.
fn being_created() -> Reported {
    Reported {
        processing: Some(true),
        processing_status: Some(PROCESSING_STATUS_CREATING.to_string()),
        config_change_status: Some(CONFIG_CHANGE_PENDING.to_string()),
        endpoint_published: false,
        modifying_properties: true,
    }
}

/// What the call that STARTED that provisioning reports for itself: the same domain in the
/// same state, with the change establishing it reported as the one being taken up — that call
/// is where the service takes it up.
fn being_initialized() -> Reported {
    Reported {
        config_change_status: Some(CONFIG_CHANGE_INITIALIZING.to_string()),
        ..being_created()
    }
}

/// What the same domain reports once the span has passed: nothing in flight, the change
/// landed, an address published and nothing being modified any more.
fn provisioned() -> Reported {
    Reported {
        processing: Some(false),
        processing_status: Some(PROCESSING_STATUS_ACTIVE.to_string()),
        config_change_status: Some(CONFIG_CHANGE_COMPLETED.to_string()),
        endpoint_published: true,
        modifying_properties: false,
    }
}

/// The `DomainStatus` `DescribeDomain` reports for `domain`.
async fn describe(emulator: &Emulator, domain: &str, case: &str) -> Value {
    let answer = emulator.describe(domain).await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected 200 from DescribeDomain, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["DomainStatus"].clone()
}

/// The `DomainStatus` the BATCH reader reports for `domain`, so it is held to the same rule
/// as the single one.
async fn describe_many(emulator: &Emulator, domain: &str, case: &str) -> Value {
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
    answer.body["DomainStatusList"][0].clone()
}

/// `DescribeDomainHealth` for `domain`, asserting it was answered. The call itself is
/// [`super::domain_health`]'s, so the URI shape is stated once.
async fn measured(emulator: &Emulator, domain: &str, case: &str) -> Value {
    let answer = super::domain_health::health(emulator, domain).await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected 200 from DescribeDomainHealth, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body.clone()
}

/// RULE (the span): the look a client's first poll takes — one round trip after the create —
/// still reports the domain being created, because the change the create started is applied
/// over the span the clock owes it rather than inside the call that accepted it. The create's
/// own answer reports that same state, bar the one member only the reporting call decides: the
/// change establishing the domain is being taken up in that call and is accepted and waiting
/// for the cluster to every read afterwards.
///
/// ONE row and ONE look, deliberately: this is the only case whose look is not held in place,
/// so it is kept to the fewest round trips that can state the rule — the create's own answer
/// and the read a client takes next, both inside the span the service records. What every
/// other reader answers while the domain rests there, over the whole table of create bodies,
/// is the case below, which holds the record instead of racing it.
#[tokio::test]
async fn the_look_after_a_create_reports_the_domain_still_being_created() {
    let emulator = Emulator::new();
    let row = &rows()[0];
    let case = row.case;

    let answered = reported(&created(&emulator, row).await);
    assert_eq!(
        answered,
        being_initialized(),
        "case {case}: the create answers the state its provisioning rests in, got {answered:?}"
    );

    // The ONE look a client's first poll takes: the provisioning is still in flight, so the
    // client is told to come back for it.
    let read = reported(&describe(&emulator, row.domain, case).await);
    assert_eq!(
        read,
        being_created(),
        "case {case}: the look after the create reports the domain still being created, got \
         {read:?}"
    );
}

/// RULE (the projection): while a domain's provisioning is in flight every read the service
/// answers out of that projection says so, and each of those reads reports the settled
/// configuration once the span the clock owes it has passed.
#[tokio::test]
async fn every_reader_answers_from_the_in_progress_projection_while_a_domain_is_created() {
    let emulator = Emulator::new();

    for row in rows() {
        let case = row.case;
        created(&emulator, &row).await;
        // The case is about the projection, not about how fast the host runs, so the record
        // is held resting in the state the create left it in — for the span work on a domain
        // is owed, which the wait below then lands.
        provisioning_in_flight(&emulator, row.domain);

        // === the descriptors ===
        for (reader, status) in [
            ("DescribeDomain", describe(&emulator, row.domain, case).await),
            (
                "DescribeDomains",
                describe_many(&emulator, row.domain, case).await,
            ),
        ] {
            let read = reported(&status);
            assert_eq!(
                read,
                being_created(),
                "case {case} ({reader}): expected the in-progress projection, got {read:?}"
            );
            assert_eq!(
                status["ChangeProgressDetails"]["InitiatedBy"].as_str(),
                Some(INITIATED_BY_CUSTOMER),
                "case {case} ({reader}): the change was started by the customer's call, got {:?}",
                status["ChangeProgressDetails"]
            );
            // "Information about the domain properties that are currently being modified":
            // one entry per property the change is establishing, each naming the value it is
            // moving to and carrying the empty active value a property that had none before
            // reports.
            for entry in status["ModifyingProperties"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case} ({reader}): expected ModifyingProperties"))
            {
                assert!(
                    !string_member(entry, "Name", case).is_empty()
                        && string_member(entry, "ActiveValue", case).is_empty(),
                    "case {case} ({reader}): expected a named property with no active value, \
                     got {entry:?}"
                );
            }
        }

        // === the configuration: the options the change is applying are being applied ===
        let config = emulator.describe_config(row.domain).await;
        let config = config.body["DomainConfig"].clone();
        assert_eq!(
            config["ChangeProgressDetails"]["ConfigChangeStatus"].as_str(),
            Some(CONFIG_CHANGE_PENDING),
            "case {case} (DescribeDomainConfig): expected the change pre-terminal, got {:?}",
            config["ChangeProgressDetails"]
        );
        assert!(
            config["ModifyingProperties"]
                .as_array()
                .is_some_and(|list| !list.is_empty()),
            "case {case} (DescribeDomainConfig): expected the properties being modified, got {:?}",
            config["ModifyingProperties"]
        );
        for container in applied_containers(&row) {
            assert_eq!(
                config[&container]["Status"]["State"].as_str(),
                Some(OPTION_STATE_PROCESSING),
                "case {case} ({container}): an option being applied is {OPTION_STATE_PROCESSING}, \
                 got {:?}",
                config[&container]
            );
        }

        // === the change's own progress: its properties are PENDING, none completed ===
        let progress = progress_status(&emulator, row.domain, None).await;
        let progress_case = format!("{case} (DescribeDomainChangeProgress)");
        assert_eq!(
            (
                progress["Status"].as_str(),
                progress["ConfigChangeStatus"].as_str(),
            ),
            (Some(CHANGE_STATUS_PENDING), Some(CONFIG_CHANGE_PENDING)),
            "case {progress_case}: expected a change waiting for the cluster, got {progress:?}"
        );
        let pending = string_list(&progress, "PendingProperties", &progress_case);
        assert!(
            !pending.is_empty()
                && string_list(&progress, "CompletedProperties", &progress_case).is_empty(),
            "case {progress_case}: the properties of a change that has not landed are pending, \
             got {progress:?}"
        );

        // === the health of a cluster that is not up: nothing measured ===
        let unhealthy = measured(&emulator, row.domain, case).await;
        assert_eq!(
            (
                unhealthy["DomainState"].as_str(),
                unhealthy["ClusterHealth"].as_str(),
                unhealthy["TotalShards"].as_str(),
                unhealthy["TotalUnAssignedShards"].as_str(),
                unhealthy["EnvironmentInformation"].is_null(),
            ),
            (
                Some(DOMAIN_STATE_PROCESSING),
                Some(NOT_AVAILABLE),
                Some(NOT_AVAILABLE),
                Some(NOT_AVAILABLE),
                true,
            ),
            "case {case} (DescribeDomainHealth): a cluster that is not up cannot be measured, \
             got {unhealthy:?}"
        );

        // === the node census: refused, because the nodes do not exist yet ===
        let nodes = describe_nodes(&emulator, row.domain).await;
        assert_eq!(
            (nodes.status, error_code(&nodes).as_str()),
            (424, "DependencyFailureException"),
            "case {case} (DescribeDomainNodes): expected the modelled dependency failure, got \
             {} with {:?}",
            nodes.status,
            nodes.body
        );
        assert_eq!(
            nodes.body["message"].as_str(),
            Some(NODE_INFORMATION_UNAVAILABLE),
            "case {case} (DescribeDomainNodes): expected the service's sentence, got {:?}",
            nodes.body
        );

        // === a second change: refused for the one already being applied ===
        let refused = emulator
            .update_config(
                row.domain,
                json!({ "SnapshotOptions": { "AutomatedSnapshotStartHour": 7 } }),
            )
            .await;
        assert_eq!(
            (refused.status, error_code(&refused).as_str()),
            (400, "ValidationException"),
            "case {case} (UpdateDomainConfig): expected the change in progress to serialize the \
             next one, got {} with {:?}",
            refused.status,
            refused.body
        );
        assert_eq!(
            refused.body["message"].as_str(),
            change_already_in_progress().message.as_deref(),
            "case {case} (UpdateDomainConfig): expected the service's sentence, got {:?}",
            refused.body
        );

        // === and the settled half of every row, read once the condition a client polls for
        // has held ===
        let settled = settled_domain(&emulator, row.domain).await;
        let read = reported(&settled);
        assert_eq!(
            read,
            provisioned(),
            "case {case}: once the span has passed the domain reports itself provisioned, got \
             {read:?}"
        );
        let read = reported(&describe_many(&emulator, row.domain, case).await);
        assert_eq!(
            read,
            provisioned(),
            "case {case} (DescribeDomains): the batch reader reports the same provisioned \
             domain, got {read:?}"
        );

        let config = emulator.describe_config(row.domain).await;
        let config = config.body["DomainConfig"].clone();
        assert_eq!(
            config["ChangeProgressDetails"]["ConfigChangeStatus"].as_str(),
            Some(CONFIG_CHANGE_COMPLETED),
            "case {case} (DescribeDomainConfig, settled): expected the change landed, got {:?}",
            config["ChangeProgressDetails"]
        );
        for container in applied_containers(&row) {
            assert_eq!(
                config[&container]["Status"]["State"].as_str(),
                Some(OPTION_STATE_ACTIVE),
                "case {case} ({container}, settled): an applied option is {OPTION_STATE_ACTIVE}, \
                 got {:?}",
                config[&container]
            );
        }

        let progress = progress_status(&emulator, row.domain, None).await;
        let progress_case = format!("{case} (DescribeDomainChangeProgress, settled)");
        assert_eq!(
            (
                progress["Status"].as_str(),
                progress["ConfigChangeStatus"].as_str(),
            ),
            (Some(CHANGE_STATUS_COMPLETED), Some(CONFIG_CHANGE_COMPLETED)),
            "case {progress_case}: expected the change landed, got {progress:?}"
        );
        assert_eq!(
            (
                string_list(&progress, "CompletedProperties", &progress_case),
                string_list(&progress, "PendingProperties", &progress_case),
            ),
            (pending, Vec::new()),
            "case {progress_case}: the properties that were pending have completed, got \
             {progress:?}"
        );

        let healthy = measured(&emulator, row.domain, case).await;
        assert_eq!(
            (
                healthy["DomainState"].as_str(),
                healthy["ClusterHealth"].as_str(),
                healthy["TotalUnAssignedShards"].as_str(),
            ),
            (
                Some(PROCESSING_STATUS_ACTIVE),
                Some(CLUSTER_HEALTH_GREEN),
                Some("0"),
            ),
            "case {case} (DescribeDomainHealth, settled): expected a measured cluster, got \
             {healthy:?}"
        );

        let nodes = describe_nodes(&emulator, row.domain).await;
        assert_eq!(
            nodes.status, 200,
            "case {case} (DescribeDomainNodes, settled): expected the census of a provisioned \
             domain, got {} with {:?}",
            nodes.status, nodes.body
        );
    }
}
