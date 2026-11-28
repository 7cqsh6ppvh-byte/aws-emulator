// SPDX-License-Identifier: CC0-1.0

//! WHICH CLUSTER a launched Amazon EC2 instance joins, over the CARRIERS one agent
//! configuration can travel to the instance in — driven end to end over the shared wire
//! harness in [`crate::ecs_wire`] with the Amazon EC2 service mounted beside this one on the
//! same engine, so every host is launched through EC2's OWN `RunInstances` and every value
//! asserted is read back through `ListContainerInstances` and `DescribeContainerInstances`.
//!
//! # The rule under test
//!
//! > A RUNNING Amazon EC2 instance of the account whose user-data program configures the
//! > container agent with a cluster of the account is a registered container instance of that
//! > cluster — `ACTIVE`, with its agent connected, reporting its own `ec2InstanceId` — whatever
//! > carrier the document holding that configuration arrived in; an instance whose user data
//! > configures no cluster is capacity of none.
//!
//! `RegisterContainerInstance` is the registration itself ("this action is only used by the
//! Amazon ECS agent, and it is not intended for use outside of the agent. Registers an EC2
//! instance into the specified cluster"), and the agent runs ON the instance: it reads
//! `ECS_CLUSTER` out of its own configuration file, which the documented way of joining a
//! cluster appends to ("echo ECS_CLUSTER=<cluster> >> /etc/ecs/ecs.config"). The cluster is
//! therefore whatever the instance's own user-data program leaves in that file, and cloud-init
//! reads the form of a document off the document's own header after unwrapping the carrier it
//! arrived in — so the carrier decides nothing about which cluster is joined.
//! Source for the projection each assertion reads: `smithy_query(query="operation",
//! operation="ListContainerInstances,DescribeContainerInstances")` (`ContainerInstance`:
//! `ec2InstanceId`, `status`, `agentConnected`).
//!
//! # What the rows span
//!
//! The CARRIER, which is the dimension `agent_configuration_forms` does not span (it spans the
//! form of the document itself): a MIME multipart archive whose cloud-config part writes the
//! configuration file, the same archive carrying its shell document under a transfer encoding,
//! a `#cloud-config-archive` list naming a shell document, a boothook that appends the
//! assignment, the documented shell script arriving gzip-compressed, and an archive that
//! configures no cluster at all. Each row names a cluster of its own, so what a row joined is
//! read off that cluster alone.
//!
//! Every wait below looks again for the CONDITION it waits on ([`crate::ecs_wire::poll_until`]),
//! so a loaded machine polls more often instead of failing.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    create_cluster, ec2_element, ec2_form, emulator_with_ec2, list, ok, poll_until, SIGNED_REGION,
};

/// The AMI every launch boots. Well-formed (`ami-<17 hexadecimal digits>`), which is all a
/// launch needs; which AMI carries the container agent is not a fact this emulator publishes.
const IMAGE_ID: &str = "ami-0123456789abcdef0";

/// The instance type every host is launched as.
const INSTANCE_TYPE: &str = "t3.micro";

/// `ContainerInstance$status` of a registered host.
const ACTIVE: &str = "ACTIVE";

/// The file the agent reads its configuration out of on the instance it runs on.
const AGENT_CONFIG_PATH: &str = "/etc/ecs/ecs.config";

/// The boundary the MIME archives below delimit their parts with.
const BOUNDARY: &str = "==ECSCARRIER==";

/// `bytes` as the base64 text that stands for them — the form `UserData` travels in ("user data
/// must be base64-encoded", `RunInstancesRequest$UserData`).
fn encoded(bytes: &[u8]) -> String {
    use ::base64::Engine as _;

    ::base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// `bytes` as the gzip member that stands for them, which is the compressed carrier cloud-init
/// accepts user data in.
fn compressed(bytes: &[u8]) -> Vec<u8> {
    use ::std::io::Write as _;

    let mut writer = ::flate2::write::GzEncoder::new(Vec::new(), ::flate2::Compression::default());
    writer.write_all(bytes).expect("the gzip member is written");
    writer.finish().expect("the gzip member is finished")
}

/// The documented shell line that appends the agent's `ECS_CLUSTER` assignment to its
/// configuration file, as a script document.
fn shell_script(cluster: &str) -> String {
    format!("#!/bin/sh\nmkdir -p /etc/ecs\necho ECS_CLUSTER={cluster} >> {AGENT_CONFIG_PATH}\n")
}

/// A MIME multipart message carrying `parts`, each entry a `Content-Type`, an optional
/// `Content-Transfer-Encoding` and the body it declares.
fn mime_archive(parts: &[(&str, Option<&str>, String)]) -> String {
    let mut message = format!(
        "Content-Type: multipart/mixed; boundary=\"{BOUNDARY}\"\nMIME-Version: 1.0\n\n"
    );
    for (media_type, transfer_encoding, body) in parts {
        message.push_str(&format!("--{BOUNDARY}\n"));
        message.push_str(&format!("Content-Type: {media_type}; charset=\"us-ascii\"\n"));
        message.push_str("MIME-Version: 1.0\n");
        if let Some(encoding) = transfer_encoding {
            message.push_str(&format!("Content-Transfer-Encoding: {encoding}\n"));
        }
        message.push('\n');
        message.push_str(body);
        message.push('\n');
    }
    message.push_str(&format!("--{BOUNDARY}--\n"));
    message
}

/// How one row's launch CARRIES the agent's configuration to the instance.
#[derive(Debug, Clone, Copy)]
enum Carrier {
    /// A MIME multipart archive whose `text/cloud-config` part writes the configuration file,
    /// beside a shell part that configures nothing — the carrier AWS documents for combining
    /// several user-data documents on one launch.
    MimeWrittenFile,
    /// The same archive carrying the documented shell script as a `text/x-shellscript` part
    /// under a transfer encoding of its own.
    MimeEncodedScript,
    /// A `#cloud-config-archive`: the same list of documents written as YAML, one entry naming
    /// the shell document's media type.
    ConfigArchiveScript,
    /// A `#cloud-boothook`, the script form cloud-init runs on every boot.
    Boothook,
    /// The documented shell script, gzip-compressed: cloud-init decompresses user data that
    /// arrives compressed and reads the document inside.
    GzipScript,
    /// A MIME multipart archive whose parts configure no cluster.
    MimeNoCluster,
}

impl Carrier {
    /// The `UserData` a launch of this carrier holds for `cluster`.
    fn user_data(self, cluster: &str) -> String {
        match self {
            Self::MimeWrittenFile => encoded(
                mime_archive(&[
                    (
                        "text/cloud-config",
                        None,
                        format!(
                            "#cloud-config\nwrite_files:\n  - path: {AGENT_CONFIG_PATH}\n    \
                             content: |\n      ECS_CLUSTER={cluster}\n"
                        ),
                    ),
                    (
                        "text/x-shellscript",
                        None,
                        "#!/bin/sh\nyum update -y\n".to_string(),
                    ),
                ])
                .as_bytes(),
            ),
            Self::MimeEncodedScript => encoded(
                mime_archive(&[(
                    "text/x-shellscript",
                    Some("base64"),
                    encoded(shell_script(cluster).as_bytes()),
                )])
                .as_bytes(),
            ),
            Self::ConfigArchiveScript => encoded(
                format!(
                    "#cloud-config-archive\n- type: text/x-shellscript\n  content: |\n    \
                     #!/bin/sh\n    mkdir -p /etc/ecs\n    echo ECS_CLUSTER={cluster} >> \
                     {AGENT_CONFIG_PATH}\n"
                )
                .as_bytes(),
            ),
            Self::Boothook => encoded(
                format!(
                    "#cloud-boothook\nmkdir -p /etc/ecs\necho ECS_CLUSTER={cluster} >> \
                     {AGENT_CONFIG_PATH}\n"
                )
                .as_bytes(),
            ),
            Self::GzipScript => encoded(&compressed(shell_script(cluster).as_bytes())),
            Self::MimeNoCluster => encoded(
                mime_archive(&[
                    (
                        "text/cloud-config",
                        None,
                        "#cloud-config\npackage_update: true\n".to_string(),
                    ),
                    (
                        "text/x-shellscript",
                        None,
                        "#!/bin/sh\nyum update -y\n".to_string(),
                    ),
                ])
                .as_bytes(),
            ),
        }
    }
}

/// One row: the carrier the configuration arrives in, and the cluster the host must join
/// (empty for a row that joins none).
struct Row {
    case: &'static str,
    carrier: Carrier,
    joins: &'static str,
}

/// The clusters the rows join — one per row, so what a row joined is read off its own cluster.
const MIME_WRITTEN_CLUSTER: &str = "carriersmimefile";
const MIME_SCRIPT_CLUSTER: &str = "carriersmimescript";
const CONFIG_ARCHIVE_CLUSTER: &str = "carriersarchive";
const BOOTHOOK_CLUSTER: &str = "carriersboothook";
const GZIP_CLUSTER: &str = "carriersgzip";

/// Every cluster this suite creates, which is also every cluster the unconfigured row must be
/// capacity of none of.
const CLUSTERS: [&str; 5] = [
    MIME_WRITTEN_CLUSTER,
    MIME_SCRIPT_CLUSTER,
    CONFIG_ARCHIVE_CLUSTER,
    BOOTHOOK_CLUSTER,
    GZIP_CLUSTER,
];

const ROWS: [Row; 6] = [
    Row {
        case: "a MIME archive whose cloud-config part writes the configuration file",
        carrier: Carrier::MimeWrittenFile,
        joins: MIME_WRITTEN_CLUSTER,
    },
    Row {
        case: "a MIME archive whose shell part carries its own transfer encoding",
        carrier: Carrier::MimeEncodedScript,
        joins: MIME_SCRIPT_CLUSTER,
    },
    Row {
        case: "a cloud-config-archive naming a shell document",
        carrier: Carrier::ConfigArchiveScript,
        joins: CONFIG_ARCHIVE_CLUSTER,
    },
    Row {
        case: "a boothook that appends the assignment",
        carrier: Carrier::Boothook,
        joins: BOOTHOOK_CLUSTER,
    },
    Row {
        case: "the documented shell script, gzip-compressed",
        carrier: Carrier::GzipScript,
        joins: GZIP_CLUSTER,
    },
    Row {
        case: "a MIME archive that configures no cluster",
        carrier: Carrier::MimeNoCluster,
        joins: "",
    },
];

/// Create the one VPC and subnet every launch below is placed in, and answer the subnet's id.
async fn network(router: &MultiServiceRouter, case: &str) -> String {
    let vpc = ec2_element(
        &ec2_form(router, "CreateVpc", &[("CidrBlock", "10.71.0.0/16")], case).await,
        "vpcId",
        case,
    );
    let zone = format!("{SIGNED_REGION}a");
    let subnet = ec2_form(
        router,
        "CreateSubnet",
        &[
            ("VpcId", vpc.as_str()),
            ("CidrBlock", "10.71.0.0/20"),
            ("AvailabilityZone", zone.as_str()),
        ],
        case,
    )
    .await;
    ec2_element(&subnet, "subnetId", case)
}

/// Launch ONE instance carrying `row`'s configuration into `subnet`, answering its id.
async fn launch(router: &MultiServiceRouter, row: &Row, subnet: &str) -> String {
    let user_data = row.carrier.user_data(row.joins);
    let launched = ec2_form(
        router,
        "RunInstances",
        &[
            ("ImageId", IMAGE_ID),
            ("InstanceType", INSTANCE_TYPE),
            ("SubnetId", subnet),
            ("MinCount", "1"),
            ("MaxCount", "1"),
            ("UserData", user_data.as_str()),
        ],
        row.case,
    )
    .await;
    ec2_element(&launched, "instanceId", row.case)
}

/// What a client waiting for its hosts does: read the instances back through Amazon EC2's own
/// describe. The guest of an instance comes up when its launch has finished starting, which is
/// a move that service's own clock owes it, so a client that reads its instances is what
/// materialises the boot that RUNS the user-data program.
async fn describe_instances(router: &MultiServiceRouter, case: &str) {
    let _ = ec2_form(router, "DescribeInstances", &[], case).await;
}

/// The `ec2InstanceId`s `cluster` reports `ACTIVE`, agent-connected capacity for, read back
/// through the listing a client walks first and the describe over what it answered.
async fn capacity_of(router: &MultiServiceRouter, cluster: &str, case: &str) -> BTreeSet<String> {
    let listed = ok(
        router,
        "ListContainerInstances",
        json!({ "cluster": cluster }),
        case,
    )
    .await;
    let arns: Vec<String> = list(&listed, "containerInstanceArns", case)
        .iter()
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect();
    if arns.is_empty() {
        return BTreeSet::new();
    }
    let described = ok(
        router,
        "DescribeContainerInstances",
        json!({ "cluster": cluster, "containerInstances": arns }),
        case,
    )
    .await;
    list(&described, "containerInstances", case)
        .iter()
        .filter(|instance| {
            instance["status"].as_str() == Some(ACTIVE)
                && instance["agentConnected"].as_bool() == Some(true)
        })
        .filter_map(|instance| instance["ec2InstanceId"].as_str().map(str::to_string))
        .collect()
}

/// That same capacity as a document a wait can settle on, so the poll reads the surface a
/// client reads.
async fn reported_capacity(router: &MultiServiceRouter, cluster: &str, case: &str) -> Value {
    describe_instances(router, case).await;
    let held: Vec<String> = capacity_of(router, cluster, case).await.into_iter().collect();
    json!({ "cluster": cluster, "hosts": held })
}

/// RULE: the cluster a host joins is the one its agent's configuration names on the instance,
/// whatever carrier the document holding that configuration arrived in.
#[tokio::test]
async fn a_host_joins_its_configured_cluster_whatever_carrier_brought_the_document() {
    let case = "the configuration-carrier table";
    let router = emulator_with_ec2();
    for cluster in CLUSTERS {
        create_cluster(&router, cluster, case).await;
    }
    let subnet = network(&router, case).await;

    // Every row's host is launched before anything is read, so the whole table shares one
    // registration span rather than waiting one out per row.
    let mut launched: Vec<String> = Vec::new();
    for row in &ROWS {
        launched.push(launch(&router, row, &subnet).await);
    }

    for (row, instance_id) in ROWS.iter().zip(&launched) {
        if row.joins.is_empty() {
            continue;
        }
        let cluster = row.joins;
        let wanted = json!({ "cluster": cluster, "hosts": [instance_id] });
        let read = poll_until(
            row.case,
            &format!("{cluster} to report {ACTIVE}, agent-connected capacity for {instance_id}"),
            || reported_capacity(&router, cluster, row.case),
            |held| held == &wanted,
        )
        .await;
        assert_eq!(
            read, wanted,
            "case {:?}: expected {cluster} to report capacity for {instance_id:?}, got {read}",
            row.case
        );
    }

    // And the row whose archive configures no cluster is capacity of none of them: read after
    // every other row has settled, so this is not merely a registration that had not happened
    // yet.
    let unconfigured: Vec<&String> = ROWS
        .iter()
        .zip(&launched)
        .filter(|(row, _)| row.joins.is_empty())
        .map(|(_, instance_id)| instance_id)
        .collect();
    for cluster in CLUSTERS {
        let held = capacity_of(&router, cluster, case).await;
        for instance_id in &unconfigured {
            assert!(
                !held.contains(instance_id.as_str()),
                "case {case:?}: expected {cluster} to report no capacity for the host whose user \
                 data configures no cluster ({instance_id:?}), got {held:?}"
            );
        }
    }
}
