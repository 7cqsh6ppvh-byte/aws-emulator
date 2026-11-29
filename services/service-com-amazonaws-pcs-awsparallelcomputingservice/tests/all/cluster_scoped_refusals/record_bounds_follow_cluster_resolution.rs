// SPDX-License-Identifier: CC0-1.0

//! WHEN a bound this service holds a stored PCS record to is asked, relative to resolving the
//! `clusterIdentifier` the record would be written under.
//!
//! RULE under test: only a bound the MODEL declares is a rule about the request at the
//! boundary; a bound this emulator imposes on the RECORD it would write — the ceiling on a
//! caller-sized list the model leaves unbounded, the ceiling on the tag set a resource holds —
//! is a rule about a resource inside a cluster, so it is asked only once that cluster has
//! resolved. A request naming no cluster is therefore answered about the cluster, whatever the
//! rest of its body carries: the modelled `ResourceNotFoundException` with the service's fixed
//! cluster sentence for the generated-id form, the permissions failure for a cluster NAME on an
//! operation whose resource is nested in one. That matters to a client that branches on the
//! error code, because a not-found means "the cluster is not there (yet)" and is retried, while
//! a constraint violation naming a member the caller is free to send is not.
//!
//! The other half, pinned beside it: the bounds themselves are unchanged — the same bodies,
//! sent against a cluster that DOES resolve, are refused by the bound, with the member it is
//! about or the resource whose tag set it is about.
//!
//! The rows span what the rule generalises over: which operation (a child create, a child
//! update and an update of the cluster itself), which bound (a list ceiling and the tag
//! ceiling), which member carries the over-sized value, and both forms `ClusterIdentifier`
//! admits.
//!
//! Driven over the awsJson1_0 wire through the router the emulator serves from, on the harness
//! [`crate::cluster_lifecycle`] builds. Each test builds its own engine, and nothing here waits
//! on the wall clock.

use serde_json::{json, Map, Value};
use service_com_amazonaws_pcs_awsparallelcomputingservice::service::wire::CLIENT_ERROR_STATUS;
use service_com_amazonaws_pcs_awsparallelcomputingservice::state::{
    MAX_STORED_LIST_ENTRIES, MAX_TAGS_PER_RESOURCE,
};

use super::{
    assert_cluster_not_found, create_cluster, create_compute_node_group, error_code, not_authorized,
};
use crate::cluster_lifecycle::{call, emulator};

/// The queue the update rows address, created inside the resolvable cluster.
const HELD_QUEUE: &str = "bounded-queue";

/// The compute node group that queue assigns its jobs to.
const HELD_NODES: &str = "bounded-held-nodes";

/// The queue the create rows ask for: a name no queue of the cluster holds, so nothing but the
/// bound can refuse the create.
const CREATED_QUEUE: &str = "bounded-create";

/// The compute node group the create row asks for, likewise a name nothing holds.
const CREATED_NODES: &str = "bounded-nodes";

/// One entry more than the ceiling this emulator holds a stored list to, as association
/// entries that name NO compute node group (`ComputeNodeGroupConfiguration`'s one member is
/// optional), so the list's LENGTH is the only thing over a bound.
fn associations_past_the_ceiling() -> Value {
    (0..=MAX_STORED_LIST_ENTRIES)
        .map(|_| json!({}))
        .collect::<Vec<Value>>()
        .into()
}

/// One entry more than the same ceiling, as Slurm custom settings.
fn slurm_settings_past_the_ceiling() -> Value {
    (0..=MAX_STORED_LIST_ENTRIES)
        .map(|index| json!({"parameterName": format!("Setting{index}"), "parameterValue": "1"}))
        .collect::<Vec<Value>>()
        .into()
}

/// One tag more than the ceiling a PCS resource's tag set is held to.
fn tags_past_the_ceiling() -> Value {
    (0..=MAX_TAGS_PER_RESOURCE)
        .map(|index| (format!("fill-{index:03}"), json!("value")))
        .collect::<Map<String, Value>>()
        .into()
}

/// One row: a call whose body is exactly one entry past a bound this service holds the record
/// it would write to.
struct Row {
    /// How a failing assertion names this row.
    case: &'static str,
    /// The operation under test.
    operation: &'static str,
    /// Whether the operation's own resource is NESTED in the cluster. A nested resource's
    /// unresolvable cluster NAME is a permissions failure, while an operation whose own
    /// resource IS the cluster reports the not-found for either form of identifier.
    nested: bool,
    /// The modelled error the bound itself earns once the cluster resolves.
    bound_error: &'static str,
    /// The member that refusal names, or `None` for the tag ceiling, whose refusal is about
    /// the resource rather than about a member.
    bound_member: Option<&'static str>,
    /// The request, scoped to the cluster named by the argument.
    body: fn(&str) -> Value,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a queue create whose association list is past the ceiling",
            operation: "CreateQueue",
            nested: true,
            bound_error: "ValidationException",
            bound_member: Some("computeNodeGroupConfigurations"),
            body: |cluster| {
                json!({
                    "clusterIdentifier": cluster,
                    "queueName": CREATED_QUEUE,
                    "computeNodeGroupConfigurations": associations_past_the_ceiling(),
                })
            },
        },
        Row {
            case: "a queue create whose Slurm settings are past the ceiling",
            operation: "CreateQueue",
            nested: true,
            bound_error: "ValidationException",
            bound_member: Some("slurmConfiguration.slurmCustomSettings"),
            body: |cluster| {
                json!({
                    "clusterIdentifier": cluster,
                    "queueName": CREATED_QUEUE,
                    "slurmConfiguration": {
                        "slurmCustomSettings": slurm_settings_past_the_ceiling(),
                    },
                })
            },
        },
        Row {
            case: "a queue create whose tag set is past the tag ceiling",
            operation: "CreateQueue",
            nested: true,
            bound_error: "ServiceQuotaExceededException",
            bound_member: None,
            body: |cluster| {
                json!({
                    "clusterIdentifier": cluster,
                    "queueName": CREATED_QUEUE,
                    "tags": tags_past_the_ceiling(),
                })
            },
        },
        Row {
            case: "a compute node group create whose tag set is past the tag ceiling",
            operation: "CreateComputeNodeGroup",
            nested: true,
            bound_error: "ServiceQuotaExceededException",
            bound_member: None,
            body: |cluster| {
                let mut request = create_compute_node_group(cluster, CREATED_NODES);
                request["tags"] = tags_past_the_ceiling();
                request
            },
        },
        Row {
            case: "a queue update whose association list is past the ceiling",
            operation: "UpdateQueue",
            nested: true,
            bound_error: "ValidationException",
            bound_member: Some("computeNodeGroupConfigurations"),
            body: |cluster| {
                json!({
                    "clusterIdentifier": cluster,
                    "queueIdentifier": HELD_QUEUE,
                    "computeNodeGroupConfigurations": associations_past_the_ceiling(),
                })
            },
        },
        Row {
            case: "a queue update whose Slurm settings are past the ceiling",
            operation: "UpdateQueue",
            nested: true,
            bound_error: "ValidationException",
            bound_member: Some("slurmConfiguration.slurmCustomSettings"),
            body: |cluster| {
                json!({
                    "clusterIdentifier": cluster,
                    "queueIdentifier": HELD_QUEUE,
                    "slurmConfiguration": {
                        "slurmCustomSettings": slurm_settings_past_the_ceiling(),
                    },
                })
            },
        },
        Row {
            case: "a cluster update whose Slurm settings are past the ceiling",
            operation: "UpdateCluster",
            nested: false,
            bound_error: "ValidationException",
            bound_member: Some("slurmConfiguration.slurmCustomSettings"),
            body: |cluster| {
                json!({
                    "clusterIdentifier": cluster,
                    "slurmConfiguration": {
                        "slurmCustomSettings": slurm_settings_past_the_ceiling(),
                    },
                })
            },
        },
        Row {
            case: "a cluster update whose slurmdbd settings are past the ceiling",
            operation: "UpdateCluster",
            nested: false,
            bound_error: "ValidationException",
            bound_member: Some("slurmConfiguration.slurmdbdCustomSettings"),
            body: |cluster| {
                json!({
                    "clusterIdentifier": cluster,
                    "slurmConfiguration": {
                        "slurmdbdCustomSettings": slurm_settings_past_the_ceiling(),
                    },
                })
            },
        },
    ]
}

/// RULE: a bound this service holds a stored record to never decides a request whose
/// `clusterIdentifier` resolves to no cluster — the generated-id form is answered the modelled
/// cluster not-found however far past that bound the body is.
#[tokio::test]
async fn a_record_bound_never_decides_a_request_whose_cluster_identifier_is_absent() {
    let router = emulator();

    // The generated-id alternative of the pattern
    // (`smithy_query(query="shape",shape="ClusterIdentifier")`:
    // `^(pcs_[a-zA-Z0-9]+|[A-Za-z][A-Za-z0-9-]{2,40})$`), at one character past the prefix and
    // at a width wider than this service mints. Neither names a cluster this emulator holds.
    let wider = format!("pcs_{}", "4".repeat(22));
    for identifier in ["pcs_7", wider.as_str()] {
        for row in rows() {
            let case = format!("{} naming {identifier}", row.case);
            let (status, refused) = call(&router, row.operation, &(row.body)(identifier)).await;
            assert_cluster_not_found(&case, status, &refused, identifier);
        }
    }
}

/// RULE, the other form of the identifier: a cluster NAME that resolves to nothing says nothing
/// about whose cluster it is, so an operation whose resource is nested in the cluster keeps the
/// permissions refusal and one whose own resource IS the cluster reports the not-found — in
/// neither case the refusal the body's own over-sized value would earn.
#[tokio::test]
async fn a_record_bound_never_decides_a_request_whose_cluster_name_is_absent() {
    let router = emulator();
    let absent = "no-such-cluster";

    for row in rows() {
        let case = format!("{} naming {absent}", row.case);
        let (status, refused) = call(&router, row.operation, &(row.body)(absent)).await;
        if !row.nested {
            assert_cluster_not_found(&case, status, &refused, absent);
            continue;
        }
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (CLIENT_ERROR_STATUS, "AccessDeniedException"),
            "case {case}: expected the permissions failure, got {status} with {refused}"
        );
        assert_eq!(
            refused["Message"].as_str(),
            Some(not_authorized(row.operation, absent).as_str()),
            "case {case}: expected the IAM sentence in the Message member, got {refused}"
        );
    }
}

/// RULE, the other half: the bounds themselves still hold. Each body that the rows above sent
/// against an absent cluster is refused by its OWN bound once the cluster resolves — the
/// modelled `ValidationException` naming the member, or the tag-ceiling quota refusal — so the
/// ordering above moved the question rather than dropping it.
#[tokio::test]
async fn the_same_body_is_refused_by_its_own_bound_once_the_cluster_resolves() {
    let router = emulator();

    let (status, created) = call(&router, "CreateCluster", &create_cluster("bounded-host")).await;
    assert_eq!(status, 200, "setup: CreateCluster: got {status} {created}");
    let cluster_id = created["cluster"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    // The compute node group the held queue assigns its jobs to: a stored queue has to name
    // at least one group of its own cluster (`CreateQueue`'s "You must associate 1 or more
    // compute node groups with the queue"), so the setup creates one before the queue.
    let (status, group) = call(
        &router,
        "CreateComputeNodeGroup",
        &create_compute_node_group(&cluster_id, HELD_NODES),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateComputeNodeGroup: got {status} {group}"
    );

    // The queue the update rows address. The request that follows a create observes the
    // resource settled, so there is nothing to wait for.
    let (status, queue) = call(
        &router,
        "CreateQueue",
        &json!({
            "clusterIdentifier": &cluster_id,
            "queueName": HELD_QUEUE,
            "computeNodeGroupConfigurations": [{"computeNodeGroupId": HELD_NODES}],
        }),
    )
    .await;
    assert_eq!(status, 200, "setup: CreateQueue: got {status} {queue}");

    for row in rows() {
        let case = row.case;
        let (status, refused) = call(&router, row.operation, &(row.body)(&cluster_id)).await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (CLIENT_ERROR_STATUS, row.bound_error),
            "case {case}: expected the bound's own refusal, got {status} with {refused}"
        );
        match row.bound_member {
            Some(member) => assert_eq!(
                refused["fieldList"][0]["name"].as_str(),
                Some(member),
                "case {case}: expected the refusal to name {member}, got {refused}"
            ),
            None => assert_eq!(
                refused["message"].as_str(),
                Some(
                    format!(
                        "The resultant tag set must not have more than \
                         {MAX_TAGS_PER_RESOURCE} user tags."
                    )
                    .as_str()
                ),
                "case {case}: expected the tag-ceiling sentence, got {refused}"
            ),
        }
    }

    // Nothing the refused calls asked for was persisted: the resolvable cluster still holds
    // only the queue and the compute node group the setup created.
    for (operation, member, expected) in [
        ("ListQueues", "queues", 1),
        ("ListComputeNodeGroups", "computeNodeGroups", 1),
    ] {
        let (status, listed) = call(
            &router,
            operation,
            &json!({"clusterIdentifier": &cluster_id, "maxResults": 100}),
        )
        .await;
        assert_eq!(
            (status, listed[member].as_array().map(Vec::len)),
            (200, Some(expected)),
            "case {operation} after the refusals: expected {expected} stored, got {status} \
             with {listed}"
        );
    }
}
