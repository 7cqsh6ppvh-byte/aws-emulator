// SPDX-License-Identifier: CC0-1.0

//! The STORAGE a workload of an Amazon EKS cluster asks for: the storage class it names,
//! the volume the cluster's CSI driver provisions for its claim, and the data a pod
//! leaves on that volume.
//!
//! The RULE under test: **a cluster's Kubernetes API serves the `storage.k8s.io/v1`
//! group and its `storageclasses` resource — in the group list at `/apis`, in the
//! group's own `APIResourceList`, and on the collection and the named object, so a
//! client can create a class, read it back, list it and delete it. A
//! PersistentVolumeClaim naming a class is bound by the provisioner that class names: at
//! the claim's own creation for `volumeBindingMode: Immediate`, and when a pod first
//! consumes the claim for `WaitForFirstConsumer`. The volume it is bound to is a REAL
//! resource of the component that owns that storage — for the Amazon EBS CSI driver an
//! EBS volume of the account, whose `VolumeId` is the PersistentVolume's
//! `csi.volumeHandle`, sized in the whole gibibytes EBS provisions and created with the
//! type the class's parameters name — and the claim reports `Bound` with that volume's
//! capacity. A claim whose class names a provisioner no driver of the cluster provides
//! stays `Pending`, and so does one whose class the cluster does not hold. What becomes
//! of the volume when its claim is deleted is its `persistentVolumeReclaimPolicy`: a
//! `Delete` volume is reclaimed together with the storage behind it, and a `Retain` one
//! is `Released` and keeps that storage. A pod that mounts the claim reads and writes the
//! VOLUME's own files, so what one pod wrote under the mount path the next pod mounting
//! the same claim reads.**
//!
//! Three crates have to agree for that to hold — Amazon EKS serves the cluster's
//! Kubernetes API, provisions the claims and runs the pods that mount them, Amazon EC2
//! owns the EBS volumes and the subnets whose zones they are created in, and IAM holds
//! the node role the cluster's node group runs under — so the suite lives here rather
//! than in any one of them.
//!
//! The rows differ along what the rule generalises over: the class's binding mode (both
//! values), its reclaim policy (both), its parameters (the volume type the driver reads,
//! and a class that names none), the amount of storage the claim asks for (a whole
//! gibibyte, several, and an amount below one that is rounded up to the smallest EBS
//! volume there is), the access mode it asks for, and the provisioner the class names (the
//! driver this cluster runs, and one nothing of it provides).
//!
//! Every wait is for a CONDITION, re-read until it holds or a generous deadline passes;
//! nothing here measures elapsed time.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::eks_wire::{cluster_body, ec2, eks, iam, role_arn, Answer};
use crate::query_wire::{block_of, element, elements, items_of, opt_element};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// How often a clock-owed read is looked at again, and how many times in all: nothing
/// inside the emulator sleeps for a due instant, so a condition is polled rather than
/// waited for, with a deadline far above every span this emulator owes.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);
/// See [`POLL_INTERVAL`]: 600 looks at 50ms is a 30-second deadline.
const POLLS: usize = 600;

/// How many reads a condition that must NOT come true is given before it is taken as
/// holding: a claim nothing provisions stays `Pending`, so it is read several times
/// rather than once.
const STEADY_READS: usize = 8;

/// The AWS-managed policy AWS documents for an Amazon EKS node role.
const WORKER_NODE_POLICY: &str = "arn:aws:iam::aws:policy/AmazonEKSWorkerNodePolicy";

/// The add-on that runs the Amazon EBS CSI driver on a cluster, and the provisioner that
/// driver answers for — the two names
/// `service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_volume_provisioning`
/// holds for them.
const CSI_ADDON: &str = "aws-ebs-csi-driver";
const CSI_PROVISIONER: &str = "ebs.csi.aws.com";

/// A provisioner no driver of this cluster provides, which nothing acts on.
const UNRUN_PROVISIONER: &str = "example.com/nothing-runs-this";

/// The image every pod of this suite runs: a reference no registry this emulator holds
/// answers for, so nothing is decided about the pull and what is under test is the
/// storage its container's program reads and writes.
const IMAGE: &str = "registry.example.com/stateful:1";

/// The node group the clusters of this suite run their pods on.
const NODEGROUP: &str = "storage";

/// The directory a pod of this suite mounts its claim at, and the file its program
/// leaves there.
const MOUNT_PATH: &str = "/data";
const STATE_FILE: &str = "state.txt";

/// One answer from a cluster's published Kubernetes API address.
#[derive(Debug)]
struct ApiAnswer {
    status: u16,
    /// The answer as the API server wrote it, which is what a client reads for the one
    /// path of this API that answers TEXT rather than an object: a pod's log.
    text: String,
    body: Value,
}

/// One request to that address, the way a kubeconfig-built client makes it: one HTTP/1.1
/// exchange on the port the cluster published, presenting the ACCOUNT's own credential —
/// the principal that created the cluster.
fn k8s(
    runtime: &tokio::runtime::Runtime,
    endpoint: &str,
    what: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> ApiAnswer {
    let authority = endpoint
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("{what}: expected an https endpoint, got {endpoint:?}"))
        .to_string();
    let (_, port) = authority
        .rsplit_once(':')
        .unwrap_or_else(|| panic!("{what}: the endpoint must carry a port, got {authority:?}"));
    let port: u16 = port
        .parse()
        .unwrap_or_else(|error| panic!("{what}: {port:?} must be a port: {error}"));
    let payload = body.map(Value::to_string).unwrap_or_default();
    runtime.block_on(async move {
        let mut stream = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap_or_else(|error| panic!("{what}: the published address must accept: {error}"));
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n\
             {payload}",
            crate::eks_wire::account_kubernetes_bearer_token(),
            payload.len()
        );
        stream
            .write_all(request.as_bytes())
            .await
            .unwrap_or_else(|error| panic!("{what}: the request must be written: {error}"));
        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .await
            .unwrap_or_else(|error| panic!("{what}: the answer must be read: {error}"));
        let text = String::from_utf8_lossy(&raw).to_string();
        let (head, answered) = text
            .split_once("\r\n\r\n")
            .unwrap_or_else(|| panic!("{what}: expected an HTTP answer, got {text:?}"));
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or_else(|| panic!("{what}: expected a status line, got {head:?}"));
        ApiAnswer {
            status,
            text: answered.to_string(),
            body: serde_json::from_str(answered).unwrap_or(Value::Null),
        }
    })
}

/// Poll `read` until `holds` answers true, and answer the last read; panic naming `what`
/// when the deadline passes first.
fn read_until(
    what: &str,
    mut read: impl FnMut() -> Answer,
    holds: impl Fn(&Answer) -> bool,
) -> Answer {
    let mut last = read();
    for _ in 0..POLLS {
        if holds(&last) {
            return last;
        }
        std::thread::sleep(POLL_INTERVAL);
        last = read();
    }
    panic!("expected {what}; the last read answered {last:?}");
}

/// [`read_until`] for a read of the cluster's own Kubernetes API.
fn api_until(
    what: &str,
    mut read: impl FnMut() -> ApiAnswer,
    holds: impl Fn(&ApiAnswer) -> bool,
) -> ApiAnswer {
    let mut last = read();
    for _ in 0..POLLS {
        if holds(&last) {
            return last;
        }
        std::thread::sleep(POLL_INTERVAL);
        last = read();
    }
    panic!("expected {what}; the last read answered {last:?}");
}

/// The account's own default subnets, read from EC2 rather than invented.
fn default_subnets(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime) -> Vec<String> {
    let defaults = ec2(
        router,
        runtime,
        "DescribeSubnets",
        &[
            ("Filter.1.Name", "default-for-az"),
            ("Filter.1.Value.1", "true"),
        ],
    );
    assert_eq!(
        defaults.status, 200,
        "setup: DescribeSubnets must succeed, got {defaults:?}"
    );
    let available = elements(&defaults.text, "subnetId");
    assert!(
        available.len() >= 2,
        "setup: the account must have default subnets, got {available:?}"
    );
    vec![available[0].clone(), available[1].clone()]
}

/// Create the node role the cluster's node group runs under.
fn node_role(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime, name: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "ec2.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }]
    })
    .to_string();
    let created = iam(
        router,
        runtime,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    );
    assert_eq!(
        created.status, 200,
        "setup: the node role {name:?} must be created, got {created:?}"
    );
    let attached = iam(
        router,
        runtime,
        "AttachRolePolicy",
        &[("RoleName", name), ("PolicyArn", WORKER_NODE_POLICY)],
    );
    assert_eq!(
        attached.status, 200,
        "setup: {WORKER_NODE_POLICY} must attach to {name:?}, got {attached:?}"
    );
    role_arn(name)
}

/// Create the cluster `name` and answer the address it published, once it is ACTIVE.
fn published_cluster(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    name: &str,
    subnets: &[String],
) -> String {
    let created = eks(
        router,
        runtime,
        "POST",
        "/clusters",
        Some(cluster_body(name, subnets)),
    );
    assert_eq!(
        created.status, 200,
        "setup: the cluster {name:?} must be created, got {created:?} ({})",
        created.message()
    );
    let active = read_until(
        "the cluster to reach ACTIVE with its API server address published",
        || eks(router, runtime, "GET", &format!("/clusters/{name}"), None),
        |answer| {
            answer.body["cluster"]["status"] == json!("ACTIVE")
                && answer.body["cluster"]["endpoint"].is_string()
        },
    );
    active.body["cluster"]["endpoint"]
        .as_str()
        .expect("the published API server address")
        .to_string()
}

/// Give the cluster `name` a node group with one node, and wait for its API server to
/// report that node.
fn with_a_node(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    name: &str,
    endpoint: &str,
    role: &str,
    subnets: &[String],
) {
    let nodegroup = eks(
        router,
        runtime,
        "POST",
        &format!("/clusters/{name}/node-groups"),
        Some(json!({
            "nodegroupName": NODEGROUP,
            "nodeRole": role,
            "subnets": subnets,
            "scalingConfig": { "minSize": 1, "maxSize": 1, "desiredSize": 1 },
        })),
    );
    assert_eq!(
        nodegroup.status, 200,
        "setup: the node group of {name:?} must be created, got {nodegroup:?} ({})",
        nodegroup.message()
    );
    read_until(
        "the node group to reach ACTIVE",
        || {
            eks(
                router,
                runtime,
                "GET",
                &format!("/clusters/{name}/node-groups/{NODEGROUP}"),
                None,
            )
        },
        |answer| answer.body["nodegroup"]["status"] == json!("ACTIVE"),
    );
    api_until(
        "the cluster to report the node its node group launched",
        || k8s(runtime, endpoint, "the cluster's nodes", "GET", "/api/v1/nodes", None),
        |read| {
            read.body["items"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
        },
    );
}

/// Install the Amazon EBS CSI driver add-on on `cluster` and wait until the cluster runs
/// it, which is what makes its provisioner one the cluster acts on.
fn install_csi_driver(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    cluster: &str,
) {
    let created = eks(
        router,
        runtime,
        "POST",
        &format!("/clusters/{cluster}/addons"),
        Some(json!({ "addonName": CSI_ADDON })),
    );
    assert_eq!(
        created.status, 200,
        "setup: the {CSI_ADDON} add-on must be installed, got {created:?} ({})",
        created.message()
    );
    read_until(
        "the CSI driver add-on to finish installing",
        || {
            eks(
                router,
                runtime,
                "GET",
                &format!("/clusters/{cluster}/addons/{CSI_ADDON}"),
                None,
            )
        },
        |answer| {
            matches!(
                answer.body["addon"]["status"].as_str(),
                Some("ACTIVE") | Some("DEGRADED")
            )
        },
    );
}

/// The manifest of a storage class: the provisioner, and whichever of the members a row
/// names.
fn class_manifest(row: &Row) -> Value {
    let mut manifest = json!({
        "apiVersion": "storage.k8s.io/v1",
        "kind": "StorageClass",
        "metadata": { "name": row.class },
        "provisioner": row.provisioner,
    });
    if let Some(parameters) = row.parameters {
        manifest["parameters"] = json!(parameters
            .iter()
            .copied()
            .collect::<std::collections::BTreeMap<&str, &str>>());
    }
    if let Some(policy) = row.reclaim_policy {
        manifest["reclaimPolicy"] = json!(policy);
    }
    if let Some(mode) = row.binding_mode {
        manifest["volumeBindingMode"] = json!(mode);
    }
    manifest
}

/// The manifest of a claim on that class.
fn claim_manifest(row: &Row) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "PersistentVolumeClaim",
        "metadata": { "name": row.claim },
        "spec": {
            "accessModes": [row.access_mode],
            "storageClassName": row.class,
            "resources": { "requests": { "storage": row.requested } },
        },
    })
}

/// The manifest of a pod that mounts the claim `claim` and runs `program`.
fn pod_manifest(pod: &str, claim: &str, program: &str) -> Value {
    json!({
        "metadata": { "name": pod },
        "spec": {
            "restartPolicy": "Never",
            "volumes": [{
                "name": "state",
                "persistentVolumeClaim": { "claimName": claim },
            }],
            "containers": [{
                "name": "app",
                "image": IMAGE,
                "command": ["sh", "-c", program],
                "volumeMounts": [{ "name": "state", "mountPath": MOUNT_PATH }],
            }],
        },
    })
}

/// One row of the provisioning table.
struct Row {
    case: &'static str,
    class: &'static str,
    claim: &'static str,
    /// The provisioner the class names.
    provisioner: &'static str,
    /// `parameters`, and `None` for a class that names none.
    parameters: Option<&'static [(&'static str, &'static str)]>,
    /// `reclaimPolicy`, and `None` for a class that leaves the API to default it.
    reclaim_policy: Option<&'static str>,
    /// `volumeBindingMode`, and `None` for a class that leaves the API to default it.
    binding_mode: Option<&'static str>,
    /// `spec.resources.requests.storage` of the claim.
    requested: &'static str,
    /// `spec.accessModes[0]` of the claim.
    access_mode: &'static str,
    /// What the claim must come to: the capacity the volume provides and the EBS volume
    /// type it is created with, or that nothing provisions it at all.
    provisioned: Option<Provisioned>,
}

/// What a row expects of the volume its claim is bound to.
struct Provisioned {
    /// `spec.capacity.storage` of the PersistentVolume, which is the whole gibibytes EBS
    /// provisions.
    capacity: &'static str,
    /// The size EC2 reports for the volume behind it, in GiB.
    size_gib: &'static str,
    /// The `VolumeType` EC2 reports, which is the one the class's parameters name — or
    /// EC2's own default for a class that names none.
    volume_type: &'static str,
    /// The policy the volume carries, which decides what becomes of it when the claim is
    /// deleted.
    reclaim_policy: &'static str,
}

/// The rows. The parameter names are the Amazon EBS CSI driver's own
/// (`type`, which `kubernetes_volume_provisioning::VOLUME_TYPE_PARAMETER` holds), the
/// access modes and binding modes are the API's enumerated values, and `gp2` is the EC2
/// default a volume created with no type named takes
/// (`CreateVolumeRequest$VolumeType`: "Default: gp2").
const ROWS: &[Row] = &[
    Row {
        case: "a class that waits for the first consumer, as a CSI chart writes one",
        class: "ebs-gp3-wait",
        claim: "claim-gp3-wait",
        provisioner: CSI_PROVISIONER,
        parameters: Some(&[("type", "gp3")]),
        reclaim_policy: Some("Delete"),
        binding_mode: Some("WaitForFirstConsumer"),
        requested: "4Gi",
        access_mode: "ReadWriteOnce",
        provisioned: Some(Provisioned {
            capacity: "4Gi",
            size_gib: "4",
            volume_type: "gp3",
            reclaim_policy: "Delete",
        }),
    },
    Row {
        case: "a class that provisions immediately, with a second volume type",
        class: "ebs-gp2-now",
        claim: "claim-gp2-now",
        provisioner: CSI_PROVISIONER,
        parameters: Some(&[("type", "gp2")]),
        reclaim_policy: Some("Delete"),
        binding_mode: Some("Immediate"),
        requested: "1Gi",
        access_mode: "ReadWriteOnce",
        provisioned: Some(Provisioned {
            capacity: "1Gi",
            size_gib: "1",
            volume_type: "gp2",
            reclaim_policy: "Delete",
        }),
    },
    Row {
        case: "a class naming neither policy nor binding mode, whose claim asks for less \
               than one whole unit of storage",
        class: "ebs-defaults",
        claim: "claim-defaults",
        provisioner: CSI_PROVISIONER,
        parameters: None,
        reclaim_policy: None,
        binding_mode: None,
        requested: "300Mi",
        access_mode: "ReadWriteOnce",
        provisioned: Some(Provisioned {
            // Storage is provisioned in whole gibibytes, and a claim never gets less
            // than it asked for, so an amount below one is provisioned at the smallest
            // volume there is.
            capacity: "1Gi",
            size_gib: "1",
            volume_type: "gp2",
            reclaim_policy: "Delete",
        }),
    },
    Row {
        case: "a class that keeps its volume when the claim goes, read many times over",
        class: "ebs-retain",
        claim: "claim-retain",
        provisioner: CSI_PROVISIONER,
        parameters: Some(&[("type", "gp3")]),
        reclaim_policy: Some("Retain"),
        binding_mode: Some("Immediate"),
        requested: "10Gi",
        access_mode: "ReadOnlyMany",
        provisioned: Some(Provisioned {
            capacity: "10Gi",
            size_gib: "10",
            volume_type: "gp3",
            reclaim_policy: "Retain",
        }),
    },
    Row {
        case: "a class naming a provisioner no driver of this cluster provides",
        class: "other-provisioner",
        claim: "claim-other-provisioner",
        provisioner: UNRUN_PROVISIONER,
        parameters: None,
        reclaim_policy: None,
        binding_mode: Some("Immediate"),
        requested: "1Gi",
        access_mode: "ReadWriteOnce",
        provisioned: None,
    },
];

/// The claim `claim` read back.
fn read_claim(
    runtime: &tokio::runtime::Runtime,
    endpoint: &str,
    case: &str,
    claim: &str,
) -> ApiAnswer {
    k8s(
        runtime,
        endpoint,
        case,
        "GET",
        &format!("/api/v1/namespaces/default/persistentvolumeclaims/{claim}"),
        None,
    )
}

/// The Amazon EC2 instance the node `node` of the cluster IS, read off the node's own
/// `spec.providerID` — "aws:///<availability zone>/<instance id>", which is the form the
/// in-cluster AWS integration publishes.
fn node_instance(
    runtime: &tokio::runtime::Runtime,
    endpoint: &str,
    case: &str,
    node: &str,
) -> String {
    let read = k8s(
        runtime,
        endpoint,
        case,
        "GET",
        &format!("/api/v1/nodes/{node}"),
        None,
    );
    read.body["spec"]["providerID"]
        .as_str()
        .and_then(|provider| provider.rsplit('/').next())
        .map(str::to_string)
        .unwrap_or_else(|| {
            panic!("case {case:?}: the node must name the instance it is, got {read:?}")
        })
}

/// The tags EC2 reports on a volume, as the map a client reads them as.
///
/// Each pair is read from the `<item>` of the `tagSet` that carries BOTH halves, for the
/// reason `query_wire::pairs_of` records for the awsQuery shape of the same list: a tag
/// that omitted one half would misalign every pair after it.
fn volume_tags(xml: &str) -> std::collections::BTreeMap<String, String> {
    block_of(xml, "tagSet")
        .map(|tags| {
            items_of(tags)
                .into_iter()
                .filter_map(|item| {
                    let key = elements(item, "key").into_iter().next()?;
                    let value = elements(item, "value").into_iter().next()?;
                    Some((key, value))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The EBS volume `handle` as EC2 reports it, and the refusal for one no volume of the
/// account has.
///
/// The cluster's own view of the volume is read FIRST, the way a client watching its
/// storage reads it: what the driver owes the storage is settled when the cluster is
/// asked, so a read of the volume object is what a client makes before it looks at the
/// storage behind it.
fn describe_volume(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    handle: &str,
) -> Answer {
    ec2(
        router,
        runtime,
        "DescribeVolumes",
        &[("VolumeId.1", handle)],
    )
}

/// [`describe_volume`] after a read of the cluster's own volume objects, which is the pair
/// a client polls while the driver attaches or detaches the storage.
fn described_after_a_cluster_read(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    endpoint: &str,
    case: &str,
    handle: &str,
) -> Answer {
    let _ = k8s(
        runtime,
        endpoint,
        case,
        "GET",
        "/api/v1/persistentvolumes",
        None,
    );
    describe_volume(router, runtime, handle)
}

#[test]
fn a_claim_on_a_storage_class_is_bound_to_a_volume_its_provisioner_really_created() {
    std::thread::Builder::new()
        .name("eks-dynamic-storage".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(Arc::clone(&engine));
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()
                .expect("a current-thread runtime");

            let subnets = default_subnets(&router, &runtime);
            let role = node_role(&router, &runtime, "eksStorageNodeRole");
            let cluster = "dynamic-storage";
            let endpoint = published_cluster(&router, &runtime, cluster, &subnets);
            with_a_node(&router, &runtime, cluster, &endpoint, &role, &subnets);

            // The group a client resolves the kind against before it addresses anything.
            let groups = k8s(&runtime, &endpoint, "the group list", "GET", "/apis", None);
            assert_eq!(
                groups.status, 200,
                "the group list must be served, got {groups:?}"
            );
            assert!(
                groups.body["groups"]
                    .as_array()
                    .is_some_and(|groups| groups
                        .iter()
                        .any(|group| group["name"] == json!("storage.k8s.io"))),
                "the group list must name storage.k8s.io, got {groups:?}"
            );
            let served = k8s(
                &runtime,
                &endpoint,
                "the storage group",
                "GET",
                "/apis/storage.k8s.io/v1",
                None,
            );
            assert_eq!(
                served.status, 200,
                "the storage group's resource list must be served, got {served:?}"
            );
            let storage_classes = served.body["resources"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .find(|resource| resource["name"] == json!("storageclasses"))
                .unwrap_or_else(|| {
                    panic!("the group must serve storageclasses, got {served:?}")
                });
            assert_eq!(
                (
                    storage_classes["kind"].clone(),
                    storage_classes["namespaced"].clone(),
                    storage_classes["singularName"].clone(),
                ),
                (json!("StorageClass"), json!(false), json!("storageclass")),
                "the resource is the cluster-scoped StorageClass, got {storage_classes}"
            );
            for verb in ["create", "get", "list", "delete"] {
                assert!(
                    storage_classes["verbs"]
                        .as_array()
                        .is_some_and(|verbs| verbs.contains(&json!(verb))),
                    "the resource list must name the {verb:?} verb, got {storage_classes}"
                );
            }

            // The driver is NOT installed yet, so a claim of a class naming it is
            // provisioned by nothing: the cluster runs no such driver.
            let before = k8s(
                &runtime,
                &endpoint,
                "a class created before the driver is installed",
                "POST",
                "/apis/storage.k8s.io/v1/storageclasses",
                Some(&json!({
                    "metadata": { "name": "ebs-before-driver" },
                    "provisioner": CSI_PROVISIONER,
                    "volumeBindingMode": "Immediate",
                })),
            );
            assert_eq!(
                before.status, 201,
                "the class must be created, got {before:?}"
            );
            let claimed = k8s(
                &runtime,
                &endpoint,
                "a claim made before the driver is installed",
                "POST",
                "/api/v1/namespaces/default/persistentvolumeclaims",
                Some(&json!({
                    "metadata": { "name": "claim-before-driver" },
                    "spec": {
                        "accessModes": ["ReadWriteOnce"],
                        "storageClassName": "ebs-before-driver",
                        "resources": { "requests": { "storage": "1Gi" } },
                    },
                })),
            );
            assert_eq!(
                claimed.status, 201,
                "the claim must be created, got {claimed:?}"
            );
            for look in 0..STEADY_READS {
                let read = read_claim(
                    &runtime,
                    &endpoint,
                    "a claim made before the driver is installed",
                    "claim-before-driver",
                );
                assert_eq!(
                    read.body["status"]["phase"],
                    json!("Pending"),
                    "read {look}: a claim of a class whose driver the cluster does not run \
                     stays Pending, got {read:?}"
                );
                std::thread::sleep(POLL_INTERVAL);
            }

            // Once the cluster RUNS the driver, that same claim is provisioned: nothing
            // had acted on it, and the claim itself never changed.
            install_csi_driver(&router, &runtime, cluster);
            let bound = api_until(
                "the claim to be bound once the cluster runs the driver",
                || {
                    read_claim(
                        &runtime,
                        &endpoint,
                        "a claim made before the driver is installed",
                        "claim-before-driver",
                    )
                },
                |read| read.body["status"]["phase"] == json!("Bound"),
            );
            assert!(
                bound.body["spec"]["volumeName"]
                    .as_str()
                    .is_some_and(|volume| volume.starts_with("pvc-")),
                "a bound claim names the volume its provisioner created, got {bound:?}"
            );

            for row in ROWS {
                let case = row.case;
                let created = k8s(
                    &runtime,
                    &endpoint,
                    case,
                    "POST",
                    "/apis/storage.k8s.io/v1/storageclasses",
                    Some(&class_manifest(row)),
                );
                assert_eq!(
                    created.status, 201,
                    "case {case:?}: the class must be created, got {created:?}"
                );
                assert_eq!(
                    created.body["provisioner"],
                    json!(row.provisioner),
                    "case {case:?}: the class names its provisioner, got {created:?}"
                );
                // The two members the API server DECIDES are reported whatever the
                // manifest named, so a client reads back the class its claim will be
                // bound under.
                assert_eq!(
                    created.body["reclaimPolicy"],
                    json!(row.reclaim_policy.unwrap_or("Delete")),
                    "case {case:?}: the policy the class was created with, got {created:?}"
                );
                assert_eq!(
                    created.body["volumeBindingMode"],
                    json!(row.binding_mode.unwrap_or("Immediate")),
                    "case {case:?}: the binding mode the class was created with, got \
                     {created:?}"
                );
                let read_back = k8s(
                    &runtime,
                    &endpoint,
                    case,
                    "GET",
                    &format!("/apis/storage.k8s.io/v1/storageclasses/{}", row.class),
                    None,
                );
                assert_eq!(
                    (read_back.status, read_back.body.clone()),
                    (200, created.body.clone()),
                    "case {case:?}: a read of the class answers what the create stored"
                );
                let listed = k8s(
                    &runtime,
                    &endpoint,
                    case,
                    "GET",
                    "/apis/storage.k8s.io/v1/storageclasses",
                    None,
                );
                assert_eq!(
                    listed.status, 200,
                    "case {case:?}: the collection must be listed, got {listed:?}"
                );
                assert!(
                    listed.body["items"].as_array().is_some_and(|items| items
                        .iter()
                        .any(|item| item["metadata"]["name"] == json!(row.class))),
                    "case {case:?}: the listing must hold the class, got {listed:?}"
                );

                let claimed = k8s(
                    &runtime,
                    &endpoint,
                    case,
                    "POST",
                    "/api/v1/namespaces/default/persistentvolumeclaims",
                    Some(&claim_manifest(row)),
                );
                assert_eq!(
                    claimed.status, 201,
                    "case {case:?}: the claim must be created, got {claimed:?}"
                );
                assert_eq!(
                    claimed.body["status"]["phase"],
                    json!("Pending"),
                    "case {case:?}: a claim nothing has bound yet is Pending, got \
                     {claimed:?}"
                );

                let Some(expected) = row.provisioned.as_ref() else {
                    // A class whose provisioner nothing of the cluster runs leaves its
                    // claim unbound, however often it is read.
                    for look in 0..STEADY_READS {
                        let read = read_claim(&runtime, &endpoint, case, row.claim);
                        assert_eq!(
                            read.body["status"]["phase"],
                            json!("Pending"),
                            "case {case:?}: read {look}: nothing provisions this claim, got \
                             {read:?}"
                        );
                        std::thread::sleep(POLL_INTERVAL);
                    }
                    continue;
                };

                if row.binding_mode == Some("WaitForFirstConsumer") {
                    // The binding is DELAYED until a pod uses the claim: before one
                    // does, nothing is provisioned for it.
                    for look in 0..STEADY_READS {
                        let read = read_claim(&runtime, &endpoint, case, row.claim);
                        assert_eq!(
                            read.body["status"]["phase"],
                            json!("Pending"),
                            "case {case:?}: read {look}: a claim of a class that waits for \
                             its first consumer stays Pending until a pod uses it, got \
                             {read:?}"
                        );
                        std::thread::sleep(POLL_INTERVAL);
                    }
                    let pod = format!("{}-consumer", row.claim);
                    let admitted = k8s(
                        &runtime,
                        &endpoint,
                        case,
                        "POST",
                        "/api/v1/namespaces/default/pods",
                        Some(&pod_manifest(
                            &pod,
                            row.claim,
                            &format!("printf '%s\\n' consumed > {MOUNT_PATH}/{STATE_FILE}"),
                        )),
                    );
                    assert_eq!(
                        admitted.status, 201,
                        "case {case:?}: the consuming pod must be admitted, got {admitted:?}"
                    );
                }

                let bound = api_until(
                    "the claim to be bound to a volume its provisioner created",
                    || read_claim(&runtime, &endpoint, case, row.claim),
                    |read| read.body["status"]["phase"] == json!("Bound"),
                );
                assert_eq!(
                    bound.body["status"]["capacity"]["storage"],
                    json!(expected.capacity),
                    "case {case:?}: a bound claim reports the capacity the volume \
                     provides, got {bound:?}"
                );
                let volume_name = bound.body["spec"]["volumeName"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: a bound claim names its volume, got {bound:?}")
                    })
                    .to_string();

                let volume = k8s(
                    &runtime,
                    &endpoint,
                    case,
                    "GET",
                    &format!("/api/v1/persistentvolumes/{volume_name}"),
                    None,
                );
                assert_eq!(
                    volume.status, 200,
                    "case {case:?}: the volume the claim names must be served, got {volume:?}"
                );
                assert_eq!(
                    (
                        volume.body["spec"]["capacity"]["storage"].clone(),
                        volume.body["spec"]["persistentVolumeReclaimPolicy"].clone(),
                        volume.body["spec"]["storageClassName"].clone(),
                        volume.body["status"]["phase"].clone(),
                    ),
                    (
                        json!(expected.capacity),
                        json!(expected.reclaim_policy),
                        json!(row.class),
                        json!("Bound"),
                    ),
                    "case {case:?}: the volume carries what its class decided, got {volume:?}"
                );
                assert_eq!(
                    (
                        volume.body["spec"]["claimRef"]["name"].clone(),
                        volume.body["spec"]["claimRef"]["namespace"].clone(),
                        volume.body["spec"]["claimRef"]["uid"].clone(),
                    ),
                    (
                        json!(row.claim),
                        json!("default"),
                        bound.body["metadata"]["uid"].clone(),
                    ),
                    "case {case:?}: the volume and the claim name each other, got {volume:?}"
                );
                assert_eq!(
                    volume.body["spec"]["csi"]["driver"],
                    json!(CSI_PROVISIONER),
                    "case {case:?}: the volume names the driver that created it, got \
                     {volume:?}"
                );
                let handle = volume.body["spec"]["csi"]["volumeHandle"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: the volume must carry a handle, got {volume:?}")
                    })
                    .to_string();

                // The handle names a volume the account REALLY has: EC2 answers for it,
                // with the size and the type the claim and its class decided.
                let described = describe_volume(&router, &runtime, &handle);
                assert_eq!(
                    described.status, 200,
                    "case {case:?}: EC2 must answer for {handle:?}, got {described:?}"
                );
                assert_eq!(
                    element(&described.text, "size"),
                    expected.size_gib,
                    "case {case:?}: the volume is sized in whole gibibytes, got \
                     {described:?}"
                );
                assert_eq!(
                    element(&described.text, "volumeType"),
                    expected.volume_type,
                    "case {case:?}: the volume carries the type the class named, got \
                     {described:?}"
                );
                assert!(
                    !element(&described.text, "availabilityZone").is_empty(),
                    "case {case:?}: the volume is created in a zone, got {described:?}"
                );
                let tags = volume_tags(&described.text);
                assert_eq!(
                    (
                        tags.get("CSIVolumeName").cloned(),
                        tags.get("kubernetes.io/created-for/pvc/name").cloned(),
                        tags.get("kubernetes.io/created-for/pvc/namespace").cloned(),
                    ),
                    (
                        Some(volume_name.clone()),
                        Some(row.claim.to_string()),
                        Some("default".to_string()),
                    ),
                    "case {case:?}: the driver tags the volume with the claim it created \
                     it for, got {tags:?}"
                );

                // The storage a workload MOUNTS is attached to the node that workload
                // runs on, so Amazon EC2 reports it in use by that node's instance; one no
                // pod mounts is a free volume.
                let consumer = (row.binding_mode == Some("WaitForFirstConsumer"))
                    .then(|| format!("{}-consumer", row.claim));
                if let Some(pod) = consumer.as_deref() {
                    let node = api_until(
                        "the consuming pod to be placed on a node",
                        || {
                            k8s(
                                &runtime,
                                &endpoint,
                                case,
                                "GET",
                                &format!("/api/v1/namespaces/default/pods/{pod}"),
                                None,
                            )
                        },
                        |read| read.body["spec"]["nodeName"].is_string(),
                    );
                    let node = node.body["spec"]["nodeName"]
                        .as_str()
                        .expect("the node the pod was placed on")
                        .to_string();
                    let attached = read_until(
                        "the storage to be attached to the node that mounts it",
                        || {
                            described_after_a_cluster_read(
                                &router, &runtime, &endpoint, case, &handle,
                            )
                        },
                        |answer| {
                            elements(&answer.text, "status")
                                .iter()
                                .any(|state| state == "in-use")
                        },
                    );
                    // The node it is attached to is the INSTANCE that node is, which the
                    // node's own `spec.providerID` names: `aws:///<zone>/<instance>`.
                    let instance = node_instance(&runtime, &endpoint, case, &node);
                    assert_eq!(
                        element(&attached.text, "instanceId"),
                        instance,
                        "case {case:?}: the storage is attached to the node's instance, got \
                         {attached:?}"
                    );
                    assert!(
                        element(&attached.text, "device").starts_with("/dev/"),
                        "case {case:?}: the attachment names the device it is exposed at, \
                         got {attached:?}"
                    );
                    // And it is DETACHED again once no pod mounts it.
                    let removed = k8s(
                        &runtime,
                        &endpoint,
                        case,
                        "DELETE",
                        &format!("/api/v1/namespaces/default/pods/{pod}"),
                        None,
                    );
                    assert_eq!(
                        removed.status, 200,
                        "case {case:?}: the consuming pod must be given up, got {removed:?}"
                    );
                    read_until(
                        "the storage to be detached once nothing mounts it",
                        || {
                            described_after_a_cluster_read(
                                &router, &runtime, &endpoint, case, &handle,
                            )
                        },
                        |answer| {
                            elements(&answer.text, "status")
                                .iter()
                                .any(|state| state == "available")
                        },
                    );
                } else {
                    // Freshly created storage nothing mounts is a FREE volume: Amazon EC2
                    // owes it the move out of the state a volume being created is in, and
                    // it holds no attachment at all.
                    let free = read_until(
                        "the storage no pod mounts to report that it is free",
                        || {
                            described_after_a_cluster_read(
                                &router, &runtime, &endpoint, case, &handle,
                            )
                        },
                        |answer| {
                            elements(&answer.text, "status")
                                .iter()
                                .any(|state| state == "available")
                        },
                    );
                    assert!(
                        opt_element(&free.text, "instanceId").is_none(),
                        "case {case:?}: a volume no pod mounts is attached to nothing, got \
                         {free:?}"
                    );
                }

                // What becomes of the volume when the claim goes is the volume's own
                // policy.
                let deleted = k8s(
                    &runtime,
                    &endpoint,
                    case,
                    "DELETE",
                    &format!(
                        "/api/v1/namespaces/default/persistentvolumeclaims/{}",
                        row.claim
                    ),
                    None,
                );
                assert_eq!(
                    deleted.status, 200,
                    "case {case:?}: the claim must be given up, got {deleted:?}"
                );
                if expected.reclaim_policy == "Delete" {
                    let gone = api_until(
                        "the reclaimed volume to be given up",
                        || {
                            k8s(
                                &runtime,
                                &endpoint,
                                case,
                                "GET",
                                &format!("/api/v1/persistentvolumes/{volume_name}"),
                                None,
                            )
                        },
                        |read| read.status == 404,
                    );
                    assert_eq!(
                        gone.body["message"],
                        json!(format!("persistentvolumes \"{volume_name}\" not found")),
                        "case {case:?}: the API server words a volume it no longer holds, \
                         got {gone:?}"
                    );
                    // And the STORAGE behind it is gone with it: the account no longer
                    // holds the EBS volume.
                    let released = read_until(
                        "the EBS volume behind the reclaimed volume to be deleted",
                        || {
                            described_after_a_cluster_read(
                                &router, &runtime, &endpoint, case, &handle,
                            )
                        },
                        |answer| answer.status != 200,
                    );
                    assert_eq!(
                        opt_element(&released.text, "Code"),
                        Some("InvalidVolume.NotFound".to_string()),
                        "case {case:?}: EC2 must no longer hold {handle:?}, got {released:?}"
                    );
                } else {
                    let kept = api_until(
                        "the retained volume to report that its claim is gone",
                        || {
                            k8s(
                                &runtime,
                                &endpoint,
                                case,
                                "GET",
                                &format!("/api/v1/persistentvolumes/{volume_name}"),
                                None,
                            )
                        },
                        |read| read.body["status"]["phase"] == json!("Released"),
                    );
                    assert_eq!(
                        kept.status, 200,
                        "case {case:?}: a retained volume is still held, got {kept:?}"
                    );
                    // Its storage is kept too, which is what the policy says.
                    let still = describe_volume(&router, &runtime, &handle);
                    assert_eq!(
                        still.status, 200,
                        "case {case:?}: a retained volume keeps its storage, got {still:?}"
                    );
                }

                // The class itself is a client's object: it is given up when the client
                // deletes it, and a read of it afterwards is a not-found.
                let dropped = k8s(
                    &runtime,
                    &endpoint,
                    case,
                    "DELETE",
                    &format!("/apis/storage.k8s.io/v1/storageclasses/{}", row.class),
                    None,
                );
                assert_eq!(
                    dropped.status, 200,
                    "case {case:?}: the class must be given up, got {dropped:?}"
                );
                let absent = k8s(
                    &runtime,
                    &endpoint,
                    case,
                    "GET",
                    &format!("/apis/storage.k8s.io/v1/storageclasses/{}", row.class),
                    None,
                );
                assert_eq!(
                    (absent.status, absent.body["message"].clone()),
                    (
                        404,
                        json!(format!(
                            "storageclasses.storage.k8s.io \"{}\" not found",
                            row.class
                        ))
                    ),
                    "case {case:?}: the API server words a class it no longer holds, got \
                     {absent:?}"
                );
            }
        })
        .expect("the suite's thread")
        .join()
        .expect("the suite's thread must not panic");
}

/// What a pod leaves on the volume behind its claim is read by the NEXT pod that mounts
/// the same claim: the files are the volume's, not the pod's.
///
/// The rows differ along where the data lives: a claim two pods mount in turn (the volume
/// keeps it), and a pod that writes the same path with no claim mounted at all (nothing
/// keeps it, so the second pod finds nothing).
#[test]
fn data_a_pod_wrote_on_its_claim_survives_the_pod_that_wrote_it() {
    std::thread::Builder::new()
        .name("eks-volume-data-survives".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(Arc::clone(&engine));
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()
                .expect("a current-thread runtime");

            let subnets = default_subnets(&router, &runtime);
            let role = node_role(&router, &runtime, "eksVolumeDataNodeRole");
            let cluster = "volume-data";
            let endpoint = published_cluster(&router, &runtime, cluster, &subnets);
            with_a_node(&router, &runtime, cluster, &endpoint, &role, &subnets);
            install_csi_driver(&router, &runtime, cluster);

            let class = json!({
                "metadata": { "name": "ebs-data" },
                "provisioner": CSI_PROVISIONER,
                "parameters": { "type": "gp3" },
                "reclaimPolicy": "Delete",
                "volumeBindingMode": "WaitForFirstConsumer",
            });
            let created = k8s(
                &runtime,
                &endpoint,
                "the class",
                "POST",
                "/apis/storage.k8s.io/v1/storageclasses",
                Some(&class),
            );
            assert_eq!(
                created.status, 201,
                "setup: the class must be created, got {created:?}"
            );
            let claimed = k8s(
                &runtime,
                &endpoint,
                "the claim",
                "POST",
                "/api/v1/namespaces/default/persistentvolumeclaims",
                Some(&json!({
                    "metadata": { "name": "data-claim" },
                    "spec": {
                        "accessModes": ["ReadWriteOnce"],
                        "storageClassName": "ebs-data",
                        "resources": { "requests": { "storage": "1Gi" } },
                    },
                })),
            );
            assert_eq!(
                claimed.status, 201,
                "setup: the claim must be created, got {claimed:?}"
            );

            // (the case, the claim the pods mount — `None` for a pod with no claim at
            // all, the payload the first pod writes, and whether the second pod must
            // read it back)
            let rows: &[(&str, Option<&str>, &str, bool)] = &[
                (
                    "two pods mounting one claim in turn",
                    Some("data-claim"),
                    "survives-a-reschedule",
                    true,
                ),
                (
                    "two pods writing the same path with no claim mounted",
                    None,
                    "stays-in-the-container",
                    false,
                ),
            ];

            for (case, claim, payload, survives) in rows {
                let writer = format!("writer-{}", if claim.is_some() { "claim" } else { "none" });
                let reader = format!("reader-{}", if claim.is_some() { "claim" } else { "none" });
                let write = format!(
                    "mkdir -p {MOUNT_PATH} && printf '%s\\n' {payload} > {MOUNT_PATH}/{STATE_FILE}"
                );
                let read = format!("cat {MOUNT_PATH}/{STATE_FILE}");
                let first = match claim {
                    Some(claim) => pod_manifest(&writer, claim, &write),
                    None => json!({
                        "metadata": { "name": writer },
                        "spec": {
                            "restartPolicy": "Never",
                            "containers": [{
                                "name": "app",
                                "image": IMAGE,
                                "command": ["sh", "-c", write],
                            }],
                        },
                    }),
                };
                let admitted = k8s(
                    &runtime,
                    &endpoint,
                    case,
                    "POST",
                    "/api/v1/namespaces/default/pods",
                    Some(&first),
                );
                assert_eq!(
                    admitted.status, 201,
                    "case {case:?}: the writing pod must be admitted, got {admitted:?}"
                );
                let wrote = api_until(
                    "the writing pod to finish",
                    || {
                        k8s(
                            &runtime,
                            &endpoint,
                            case,
                            "GET",
                            &format!("/api/v1/namespaces/default/pods/{writer}"),
                            None,
                        )
                    },
                    |read| {
                        matches!(
                            read.body["status"]["phase"].as_str(),
                            Some("Succeeded") | Some("Failed")
                        )
                    },
                );
                assert_eq!(
                    wrote.body["status"]["phase"],
                    json!("Succeeded"),
                    "case {case:?}: the write must succeed, got {wrote:?}"
                );
                // The pod that wrote it is GONE before the next one is admitted, which
                // is what makes the data the volume's rather than the pod's.
                let deleted = k8s(
                    &runtime,
                    &endpoint,
                    case,
                    "DELETE",
                    &format!("/api/v1/namespaces/default/pods/{writer}"),
                    None,
                );
                assert_eq!(
                    deleted.status, 200,
                    "case {case:?}: the writing pod must be given up, got {deleted:?}"
                );

                let second = match claim {
                    Some(claim) => pod_manifest(&reader, claim, &read),
                    None => json!({
                        "metadata": { "name": reader },
                        "spec": {
                            "restartPolicy": "Never",
                            "containers": [{
                                "name": "app",
                                "image": IMAGE,
                                "command": ["sh", "-c", read],
                            }],
                        },
                    }),
                };
                let admitted = k8s(
                    &runtime,
                    &endpoint,
                    case,
                    "POST",
                    "/api/v1/namespaces/default/pods",
                    Some(&second),
                );
                assert_eq!(
                    admitted.status, 201,
                    "case {case:?}: the reading pod must be admitted, got {admitted:?}"
                );
                let concluded = api_until(
                    "the reading pod to finish",
                    || {
                        k8s(
                            &runtime,
                            &endpoint,
                            case,
                            "GET",
                            &format!("/api/v1/namespaces/default/pods/{reader}"),
                            None,
                        )
                    },
                    |read| {
                        matches!(
                            read.body["status"]["phase"].as_str(),
                            Some("Succeeded") | Some("Failed")
                        )
                    },
                );
                let log = k8s(
                    &runtime,
                    &endpoint,
                    case,
                    "GET",
                    &format!("/api/v1/namespaces/default/pods/{reader}/log"),
                    None,
                );
                let written = log.text.clone();
                if *survives {
                    assert_eq!(
                        concluded.body["status"]["phase"],
                        json!("Succeeded"),
                        "case {case:?}: the read of the volume must succeed, got \
                         {concluded:?}"
                    );
                    assert_eq!(
                        written,
                        format!("{payload}\n"),
                        "case {case:?}: the next pod mounting the claim reads what the \
                         first one wrote, got {written:?}"
                    );
                    // The storage is attached to the node the pod that mounts it NOW runs
                    // on: the pod that held it is gone and another one holds it, so the
                    // attachment the first one needed must not have taken the storage
                    // away from the second.
                    let bound = read_claim(&runtime, &endpoint, case, claim.unwrap_or_default());
                    let volume_name = bound.body["spec"]["volumeName"]
                        .as_str()
                        .unwrap_or_else(|| {
                            panic!("case {case:?}: the claim must name its volume, got {bound:?}")
                        })
                        .to_string();
                    let volume = k8s(
                        &runtime,
                        &endpoint,
                        case,
                        "GET",
                        &format!("/api/v1/persistentvolumes/{volume_name}"),
                        None,
                    );
                    let handle = volume.body["spec"]["csi"]["volumeHandle"]
                        .as_str()
                        .unwrap_or_else(|| {
                            panic!("case {case:?}: the volume must carry a handle, got {volume:?}")
                        })
                        .to_string();
                    let described = read_until(
                        "the storage to be attached to the node the second pod runs on",
                        || {
                            described_after_a_cluster_read(
                                &router, &runtime, &endpoint, case, &handle,
                            )
                        },
                        |answer| {
                            elements(&answer.text, "status")
                                .iter()
                                .any(|state| state == "in-use")
                        },
                    );
                    assert!(
                        !element(&described.text, "instanceId").is_empty(),
                        "case {case:?}: the storage names the instance it is attached to, \
                         got {described:?}"
                    );
                } else {
                    assert_eq!(
                        concluded.body["status"]["phase"],
                        json!("Failed"),
                        "case {case:?}: a path no volume stands behind holds nothing for \
                         the next pod, got {concluded:?}"
                    );
                    assert!(
                        !written.contains(*payload),
                        "case {case:?}: nothing of the first pod's write is read back, got \
                         {written:?}"
                    );
                }
            }
        })
        .expect("the suite's thread")
        .join()
        .expect("the suite's thread must not panic");
}

/// What the API server REFUSES: a class or a claim no object of the API can be made of,
/// and a verb the resource does not serve.
#[test]
fn the_storage_api_refuses_what_no_object_of_it_can_be_made_of() {
    std::thread::Builder::new()
        .name("eks-storage-refusals".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(Arc::clone(&engine));
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()
                .expect("a current-thread runtime");

            let subnets = default_subnets(&router, &runtime);
            let endpoint = published_cluster(&router, &runtime, "storage-refusals", &subnets);

            // (the case, the path, the manifest, the status, the sentence the API server
            // words the refusal in) — the wording is apimachinery's own for an invalid
            // object: `<kind> "<name>" is invalid: <field>: <reason>`.
            let rows: &[(&str, &str, Value, u16, &str)] = &[
                (
                    "a class that names no provisioner",
                    "/apis/storage.k8s.io/v1/storageclasses",
                    json!({ "metadata": { "name": "no-provisioner" } }),
                    422,
                    "StorageClass \"no-provisioner\" is invalid: provisioner: Required value",
                ),
                (
                    "a class naming a reclaim policy the API does not have",
                    "/apis/storage.k8s.io/v1/storageclasses",
                    json!({
                        "metadata": { "name": "bad-policy" },
                        "provisioner": CSI_PROVISIONER,
                        "reclaimPolicy": "Keep",
                    }),
                    422,
                    "StorageClass \"bad-policy\" is invalid: reclaimPolicy: Unsupported \
                     value: \"Keep\": supported values: \"Delete\", \"Retain\", \"Recycle\"",
                ),
                (
                    "a class naming a binding mode the API does not have",
                    "/apis/storage.k8s.io/v1/storageclasses",
                    json!({
                        "metadata": { "name": "bad-binding" },
                        "provisioner": CSI_PROVISIONER,
                        "volumeBindingMode": "Later",
                    }),
                    422,
                    "StorageClass \"bad-binding\" is invalid: volumeBindingMode: Unsupported \
                     value: \"Later\": supported values: \"Immediate\", \
                     \"WaitForFirstConsumer\"",
                ),
                (
                    "a claim that asks for no access mode",
                    "/api/v1/namespaces/default/persistentvolumeclaims",
                    json!({
                        "metadata": { "name": "no-modes" },
                        "spec": { "resources": { "requests": { "storage": "1Gi" } } },
                    }),
                    422,
                    "PersistentVolumeClaim \"no-modes\" is invalid: spec.accessModes: \
                     Required value: at least 1 access mode is required",
                ),
                (
                    "a claim that asks for no storage",
                    "/api/v1/namespaces/default/persistentvolumeclaims",
                    json!({
                        "metadata": { "name": "no-storage" },
                        "spec": { "accessModes": ["ReadWriteOnce"] },
                    }),
                    422,
                    "PersistentVolumeClaim \"no-storage\" is invalid: \
                     spec.resources[storage]: Required value",
                ),
                (
                    "a claim naming an access mode the API does not have",
                    "/api/v1/namespaces/default/persistentvolumeclaims",
                    json!({
                        "metadata": { "name": "bad-mode" },
                        "spec": {
                            "accessModes": ["ReadWriteSometimes"],
                            "resources": { "requests": { "storage": "1Gi" } },
                        },
                    }),
                    422,
                    "PersistentVolumeClaim \"bad-mode\" is invalid: spec.accessModes[0]: \
                     Unsupported value: \"ReadWriteSometimes\": supported values: \
                     \"ReadWriteOnce\", \"ReadOnlyMany\", \"ReadWriteMany\", \
                     \"ReadWriteOncePod\"",
                ),
            ];

            for (case, path, manifest, status, message) in rows {
                let answered = k8s(&runtime, &endpoint, case, "POST", path, Some(manifest));
                assert_eq!(
                    answered.status, *status,
                    "case {case:?}: expected {status}, got {answered:?}"
                );
                assert_eq!(
                    answered.body["message"],
                    json!(message),
                    "case {case:?}: expected the sentence the API server words it in, got \
                     {answered:?}"
                );
            }

            // A class is IMMUTABLE once created, so the resource serves no update: a PUT
            // of one is a verb the resource does not serve rather than a write.
            let created = k8s(
                &runtime,
                &endpoint,
                "an immutable class",
                "POST",
                "/apis/storage.k8s.io/v1/storageclasses",
                Some(&json!({
                    "metadata": { "name": "immutable" },
                    "provisioner": CSI_PROVISIONER,
                })),
            );
            assert_eq!(
                created.status, 201,
                "the class must be created, got {created:?}"
            );
            let replaced = k8s(
                &runtime,
                &endpoint,
                "an immutable class",
                "PUT",
                "/apis/storage.k8s.io/v1/storageclasses/immutable",
                Some(&json!({
                    "metadata": { "name": "immutable" },
                    "provisioner": UNRUN_PROVISIONER,
                })),
            );
            assert_eq!(
                replaced.status, 405,
                "a class carries no update, got {replaced:?}"
            );
            assert_eq!(
                replaced.body["message"],
                json!(
                    "the server does not allow PUT on \
                     /apis/storage.k8s.io/v1/storageclasses/immutable"
                ),
                "the API server words a verb the resource does not serve, got {replaced:?}"
            );
            let unchanged = k8s(
                &runtime,
                &endpoint,
                "an immutable class",
                "GET",
                "/apis/storage.k8s.io/v1/storageclasses/immutable",
                None,
            );
            assert_eq!(
                unchanged.body["provisioner"],
                json!(CSI_PROVISIONER),
                "the class the create stored is the one that stands, got {unchanged:?}"
            );

            // A claim naming a class the cluster does not hold has no provisioner behind
            // it, so nothing binds it.
            let claimed = k8s(
                &runtime,
                &endpoint,
                "a claim naming a class the cluster does not hold",
                "POST",
                "/api/v1/namespaces/default/persistentvolumeclaims",
                Some(&json!({
                    "metadata": { "name": "no-such-class" },
                    "spec": {
                        "accessModes": ["ReadWriteOnce"],
                        "storageClassName": "absent",
                        "resources": { "requests": { "storage": "1Gi" } },
                    },
                })),
            );
            assert_eq!(
                claimed.status, 201,
                "the claim must be created, got {claimed:?}"
            );
            for look in 0..STEADY_READS {
                let read = read_claim(
                    &runtime,
                    &endpoint,
                    "a claim naming a class the cluster does not hold",
                    "no-such-class",
                );
                assert_eq!(
                    read.body["status"]["phase"],
                    json!("Pending"),
                    "read {look}: a claim naming a class the cluster does not hold stays \
                     Pending, got {read:?}"
                );
                std::thread::sleep(POLL_INTERVAL);
            }
        })
        .expect("the suite's thread")
        .join()
        .expect("the suite's thread must not panic");
}
