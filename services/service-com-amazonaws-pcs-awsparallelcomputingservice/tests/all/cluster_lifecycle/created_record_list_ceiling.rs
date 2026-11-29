// SPDX-License-Identifier: CC0-1.0

//! What a CREATE is allowed to PERSIST on a caller-sized list, driven over the awsJson1_0
//! wire through the same router the emulator serves from, on the harness
//! [`crate::cluster_lifecycle`] builds.
//!
//! RULE under test: every caller-sized list a write would PERSIST is held to the one ceiling
//! this store states as its own invariant (`MAX_STORED_LIST_ENTRIES`) BEFORE anything is
//! stored — on the create path exactly as on the update path — so the ceiling the update of
//! a record defends cannot be reached around by the call the record is born on. At the
//! ceiling the create succeeds and every entry is on the record its own reader answers with;
//! one entry past it the create is refused the modelled `ValidationException` naming the
//! member, and nothing is stored.
//!
//! The rows span what the rule generalises over: EVERY caller-sized list a create of this
//! service persists — a list of scalars, a list of structures and a list of MAPS, nested
//! under a configuration member and at the top level — across all three of its creates, a
//! compute node group's, a cluster's and a queue's. Each list is read at the published
//! ceiling and one entry past it.
//!
//! Each test builds its own engine, and nothing here waits on the wall clock.

use serde_json::{json, Value};
use service_com_amazonaws_pcs_awsparallelcomputingservice::service::wire::CLIENT_ERROR_STATUS;
use service_com_amazonaws_pcs_awsparallelcomputingservice::state::MAX_STORED_LIST_ENTRIES;
use smithy_server_runtime::MultiServiceRouter;

use crate::cluster_lifecycle::{call, create_cluster, create_compute_node_group, emulator};

/// The cluster the rows are scoped to, and a compute node group of it a queue can assign
/// its jobs to ("You must associate 1 or more compute node groups with the queue",
/// `CreateQueue`).
struct Host {
    cluster: String,
    group: String,
}

/// A subnet id of the form `SubnetId`'s `@pattern` admits (`^subnet-\w{8,17}$`), distinct per
/// index so a list of them carries distinct values.
fn subnet(index: usize) -> Value {
    json!(format!("subnet-{index:017x}"))
}

/// A security group id of the form `SecurityGroupId`'s `@pattern` admits (`^sg-\w{8,17}$`).
fn security_group(index: usize) -> Value {
    json!(format!("sg-{index:017x}"))
}

/// One `InstanceConfig` entry: the class `instanceConfigs` carries, a list of STRUCTURES.
fn instance_config(_index: usize) -> Value {
    json!({"instanceType": "c6i.large"})
}

/// One `SlurmCustomSetting` entry: a structure of a parameter name and its value.
fn slurm_setting(index: usize) -> Value {
    json!({"parameterName": format!("Setting{index}"), "parameterValue": "1"})
}

/// One `gres.conf` record. `GresCustomSettings`' member targets `GresCustomSettingMap`
/// (`smithy_query(query="shape",shape="GresCustomSettings")`), so this is the list whose
/// entries are themselves MAPS of attribute names to values.
fn gres_setting(index: usize) -> Value {
    json!({"Name": "gpu", "Type": format!("a100-{index}"), "File": "/dev/nvidia0"})
}

/// `entries` entries built by `entry`.
fn list(entries: usize, entry: fn(usize) -> Value) -> Value {
    (0..entries).map(entry).collect::<Vec<Value>>().into()
}

/// One row: a caller-sized list of a create request, with how to put `entries` entries of it
/// into a request and where the created resource reports the stored list.
struct ListRow {
    /// How a failing assertion names this row.
    case: &'static str,
    /// The create under test.
    operation: &'static str,
    /// The member a refusal of this list names, as the service spells it.
    member: &'static str,
    /// The request carrying `entries` entries on this list, inside the host cluster, asking
    /// for the resource named by the second argument.
    body: fn(&Host, &str, usize) -> Value,
    /// Where the created resource reports the stored list, as a path from the payload's
    /// resource member.
    reported_at: &'static [&'static str],
}

/// A `CreateComputeNodeGroup` request carrying `patch`'s members on top of the required ones.
fn compute_node_group_with(cluster: &str, name: &str, patch: Value) -> Value {
    let mut request = create_compute_node_group(cluster, name);
    if let (Some(target), Some(members)) = (request.as_object_mut(), patch.as_object()) {
        for (member, value) in members {
            target.insert(member.clone(), value.clone());
        }
    }
    request
}

/// Every caller-sized list the creates of this service persist, one row each.
fn rows() -> Vec<ListRow> {
    vec![
        ListRow {
            case: "the subnets a compute node group launches instances in",
            operation: "CreateComputeNodeGroup",
            member: "subnetIds",
            body: |host, name, entries| {
                compute_node_group_with(
                    &host.cluster,
                    name,
                    json!({"subnetIds": list(entries, subnet)}),
                )
            },
            reported_at: &["subnetIds"],
        },
        ListRow {
            case: "the instance configurations a compute node group provisions",
            operation: "CreateComputeNodeGroup",
            member: "instanceConfigs",
            body: |host, name, entries| {
                compute_node_group_with(
                    &host.cluster,
                    name,
                    json!({"instanceConfigs": list(entries, instance_config)}),
                )
            },
            reported_at: &["instanceConfigs"],
        },
        ListRow {
            case: "the security groups configured directly on a compute node group",
            operation: "CreateComputeNodeGroup",
            member: "securityGroupIds",
            body: |host, name, entries| {
                compute_node_group_with(
                    &host.cluster,
                    name,
                    json!({"securityGroupIds": list(entries, security_group)}),
                )
            },
            reported_at: &["securityGroupIds"],
        },
        ListRow {
            case: "a compute node group's Slurm settings",
            operation: "CreateComputeNodeGroup",
            member: "slurmConfiguration.slurmCustomSettings",
            body: |host, name, entries| {
                compute_node_group_with(
                    &host.cluster,
                    name,
                    json!({
                        "slurmConfiguration": {
                            "slurmCustomSettings": list(entries, slurm_setting),
                        },
                    }),
                )
            },
            reported_at: &["slurmConfiguration", "slurmCustomSettings"],
        },
        ListRow {
            case: "a compute node group's gres.conf records",
            operation: "CreateComputeNodeGroup",
            member: "slurmConfiguration.gresCustomSettings",
            body: |host, name, entries| {
                compute_node_group_with(
                    &host.cluster,
                    name,
                    json!({
                        "slurmConfiguration": {
                            "gresCustomSettings": list(entries, gres_setting),
                        },
                    }),
                )
            },
            reported_at: &["slurmConfiguration", "gresCustomSettings"],
        },
        ListRow {
            case: "the subnets a cluster's control plane is placed in",
            operation: "CreateCluster",
            member: "networking.subnetIds",
            body: |_host, name, entries| {
                let mut request = create_cluster(name, "SMALL");
                request["networking"]["subnetIds"] = list(entries, subnet);
                request
            },
            reported_at: &["networking", "subnetIds"],
        },
        ListRow {
            case: "the security groups a cluster's control-plane ENI carries",
            operation: "CreateCluster",
            member: "networking.securityGroupIds",
            body: |_host, name, entries| {
                let mut request = create_cluster(name, "SMALL");
                request["networking"]["securityGroupIds"] = list(entries, security_group);
                request
            },
            reported_at: &["networking", "securityGroupIds"],
        },
        ListRow {
            case: "a cluster's Slurm settings",
            operation: "CreateCluster",
            member: "slurmConfiguration.slurmCustomSettings",
            body: |_host, name, entries| {
                let mut request = create_cluster(name, "SMALL");
                request["slurmConfiguration"] =
                    json!({"slurmCustomSettings": list(entries, slurm_setting)});
                request
            },
            reported_at: &["slurmConfiguration", "slurmCustomSettings"],
        },
        ListRow {
            case: "a cluster's slurmdbd settings",
            operation: "CreateCluster",
            member: "slurmConfiguration.slurmdbdCustomSettings",
            body: |_host, name, entries| {
                let mut request = create_cluster(name, "SMALL");
                request["slurmConfiguration"] =
                    json!({"slurmdbdCustomSettings": list(entries, slurm_setting)});
                request
            },
            reported_at: &["slurmConfiguration", "slurmdbdCustomSettings"],
        },
        ListRow {
            case: "a cluster's cgroup settings",
            operation: "CreateCluster",
            member: "slurmConfiguration.cgroupCustomSettings",
            body: |_host, name, entries| {
                let mut request = create_cluster(name, "SMALL");
                request["slurmConfiguration"] =
                    json!({"cgroupCustomSettings": list(entries, slurm_setting)});
                request
            },
            reported_at: &["slurmConfiguration", "cgroupCustomSettings"],
        },
        ListRow {
            case: "the compute node groups a queue assigns its jobs to",
            operation: "CreateQueue",
            member: "computeNodeGroupConfigurations",
            body: |host, name, entries| {
                json!({
                    "clusterIdentifier": &host.cluster,
                    "queueName": name,
                    "computeNodeGroupConfigurations": (0..entries)
                        .map(|_| json!({"computeNodeGroupId": &host.group}))
                        .collect::<Vec<Value>>(),
                })
            },
            reported_at: &["computeNodeGroupConfigurations"],
        },
        ListRow {
            case: "a queue's Slurm settings",
            operation: "CreateQueue",
            member: "slurmConfiguration.slurmCustomSettings",
            body: |host, name, entries| {
                json!({
                    "clusterIdentifier": &host.cluster,
                    "queueName": name,
                    "computeNodeGroupConfigurations": [
                        {"computeNodeGroupId": &host.group},
                    ],
                    "slurmConfiguration": {
                        "slurmCustomSettings": list(entries, slurm_setting),
                    },
                })
            },
            reported_at: &["slurmConfiguration", "slurmCustomSettings"],
        },
    ]
}

/// The resource member a create of `operation` reports its resource on.
fn created_member(operation: &str) -> &'static str {
    match operation {
        "CreateCluster" => "cluster",
        "CreateQueue" => "queue",
        _ => "computeNodeGroup",
    }
}

/// Read the resource a create of `operation` would have minted back through that resource's
/// OWN reader, answering the whole payload: so what a create answered is held against what
/// this service stores, and so a refused create can be shown to have stored nothing.
async fn read_back(
    router: &MultiServiceRouter,
    operation: &str,
    cluster: &str,
    identifier: &str,
) -> (u16, Value) {
    let (reader, request) = match operation {
        "CreateCluster" => ("GetCluster", json!({"clusterIdentifier": identifier})),
        "CreateQueue" => (
            "GetQueue",
            json!({"clusterIdentifier": cluster, "queueIdentifier": identifier}),
        ),
        _ => (
            "GetComputeNodeGroup",
            json!({
                "clusterIdentifier": cluster,
                "computeNodeGroupIdentifier": identifier,
            }),
        ),
    };
    call(router, reader, &request).await
}

/// What `resource` reports at `path`.
fn reported(resource: &Value, path: &[&str]) -> Value {
    let mut here = resource;
    for member in path {
        here = &here[*member];
    }
    here.clone()
}

/// A cluster that can take children and one compute node group inside it. The request that
/// follows a create observes the resource settled, so there is nothing to wait for.
async fn host(router: &MultiServiceRouter, name: &str) -> Host {
    let (status, created) = call(router, "CreateCluster", &create_cluster(name, "SMALL")).await;
    assert_eq!(
        status, 200,
        "setup: CreateCluster {name}: got {status} with {created}"
    );
    let cluster = created["cluster"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    let (status, created) = call(
        router,
        "CreateComputeNodeGroup",
        &create_compute_node_group(&cluster, "host-nodes"),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateComputeNodeGroup in {cluster}: got {status} with {created}"
    );
    let group = created["computeNodeGroup"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    Host { cluster, group }
}

/// RULE: a create carrying exactly the ceiling many entries on a list it would persist is
/// accepted, and every entry is on the stored record the resource's own reader answers with.
#[tokio::test]
async fn a_create_persists_a_caller_sized_list_at_the_ceiling() {
    let router = emulator();
    let host = host(&router, "ceiling-host").await;

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let name = format!("At-The-Ceiling-{index}");
        let (status, created) = call(
            &router,
            row.operation,
            &(row.body)(&host, &name, MAX_STORED_LIST_ENTRIES),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {} at the ceiling to be accepted, got {status} with \
             {created}",
            row.operation
        );

        let resource = created[created_member(row.operation)].clone();
        assert_eq!(
            reported(&resource, row.reported_at).as_array().map(Vec::len),
            Some(MAX_STORED_LIST_ENTRIES),
            "case {case:?}: expected the create to report every entry, got {resource}"
        );

        let identifier = resource["id"].as_str().unwrap_or_default().to_string();
        let (status, read) = read_back(&router, row.operation, &host.cluster, &identifier).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the stored record to read back, got {status} with {read}"
        );
        let stored = read[created_member(row.operation)].clone();
        assert_eq!(
            reported(&stored, row.reported_at),
            reported(&resource, row.reported_at),
            "case {case:?}: expected the stored list to be the one the create answered, got \
             {stored}"
        );
    }
}

/// RULE: one entry past the ceiling is refused the modelled `ValidationException` naming the
/// member, in the framing every length ceiling of this service is stated in — and the
/// resource the request asked for is not created.
#[tokio::test]
async fn a_create_is_refused_one_entry_past_the_ceiling() {
    let router = emulator();
    let host = host(&router, "refused-host").await;

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let name = format!("Past-The-Ceiling-{index}");
        let (status, refused) = call(
            &router,
            row.operation,
            &(row.body)(&host, &name, MAX_STORED_LIST_ENTRIES + 1),
        )
        .await;
        assert_eq!(
            status, CLIENT_ERROR_STATUS,
            "case {case:?}: expected the client-error status, got {status} with {refused}"
        );
        assert_eq!(
            refused["__type"],
            json!("ValidationException"),
            "case {case:?}: expected a validation failure, got {refused}"
        );
        assert_eq!(
            refused["fieldList"][0]["name"],
            json!(row.member),
            "case {case:?}: expected the refusal to name {}, got {refused}",
            row.member
        );
        let expected = format!(
            "1 validation error(s) detected: Value at '{}' failed to satisfy constraint: \
             Member must have length less than or equal to {MAX_STORED_LIST_ENTRIES}",
            row.member
        );
        assert_eq!(
            refused["message"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: expected the standard constraint sentence, got {refused}"
        );

        // Nothing the refused call asked for was stored: the resource it named is not there,
        // which the reader states as the modelled not-found rather than as any other refusal.
        let (status, read) = read_back(&router, row.operation, &host.cluster, &name).await;
        assert_eq!(
            (status, read["__type"].as_str()),
            (CLIENT_ERROR_STATUS, Some("ResourceNotFoundException")),
            "case {case:?}: expected the resource the refused create named to be absent, got \
             {status} with {read}"
        );
    }
}
