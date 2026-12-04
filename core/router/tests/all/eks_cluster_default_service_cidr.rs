// SPDX-License-Identifier: CC0-1.0

//! The Kubernetes service CIDR Amazon EKS ASSIGNS a cluster that was created without
//! one, out of the address space of the VPC it is created in.
//!
//! RULE under test: "If you didn't specify a CIDR block when you created the cluster,
//! then Kubernetes assigns addresses from either the `10.100.0.0/16` or
//! `172.20.0.0/16` CIDR blocks"
//! (`smithy_query(query="shape", shape="KubernetesNetworkConfigResponse")`), and such a
//! block "doesn't overlap with any CIDR block assigned to the VPC that you selected"
//! (`KubernetesNetworkConfigRequest$serviceIpv4Cidr`) — the member names the two blocks in
//! that order and they sit in different RFC 1918 private ranges, so a create that named no
//! block is assigned the FIRST of them whose private range the cluster's VPC does not draw
//! from, and a cluster that named a block of its own keeps exactly that one.
//!
//! The VPC is what this suite varies, which is why it lives here rather than in the EKS
//! crate: a VPC's associated CIDR blocks are Amazon EC2's to report, so only an emulator
//! with EC2 mounted beside Amazon EKS can place a cluster in one at all.
//!
//! The table spans what the rule generalises over: a VPC in each of the three private
//! ranges, one whose range IS a documented block, one that sits inside one, one whose
//! SECOND associated range is what excludes a block, one that excludes both, and a cluster
//! that named a block of its own — so no row is about one recorded VPC.
//!
//! Every row is driven through all FOUR calls that report the cluster's network over that
//! VPC: the create that settles the block, the describe that reads the record back, a LATER
//! describe of the same cluster, and the delete whose own projection of the record is the
//! terminal read of it. The block is stored on the cluster rather than recomputed per
//! response, so each of them reports the one block the create assigned.
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so it is built —
//! and the requests driven — on a sized thread.
//!
//! The request harness is the test crate's own: `eks_wire` for the drivers and the
//! answer, `query_wire` for the XML readers.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use service_com_amazonaws_eks_awswesleyfrontend::state::SERVICE_IPV4_CIDR_BLOCKS;

use crate::eks_wire::{ec2, eks, role_arn, REGION};
use crate::query_wire::element;

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The two blocks the model documents, as this service orders them: the one a cluster
/// whose VPC draws from no `10.0.0.0/8` range is assigned, and the other one.
const PREFERRED: &str = "10.100.0.0/16";
/// See [`PREFERRED`].
const ALTERNATE: &str = "172.20.0.0/16";

/// One row: the VPC a cluster is created in, the two subnets it gets, the block the
/// create NAMES (`None` for a create that names none), and the service CIDR Amazon EKS
/// must report for it.
struct Row {
    case: &'static str,
    cluster: &'static str,
    /// The VPC's primary range.
    vpc_cidr: &'static str,
    /// A second range associated with that VPC, for the row where the overlap is with
    /// a block that is not the primary one.
    secondary_cidr: Option<&'static str>,
    /// Two subnets inside the VPC, one per Availability Zone.
    subnet_cidrs: [&'static str; 2],
    /// The `kubernetesNetworkConfig.serviceIpv4Cidr` the create carries.
    requested: Option<&'static str>,
    assigned: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a VPC in the ten range, which the preferred block comes out of",
        cluster: "default-cidr-ten",
        vpc_cidr: "10.30.0.0/16",
        secondary_cidr: None,
        subnet_cidrs: ["10.30.1.0/24", "10.30.2.0/24"],
        requested: None,
        assigned: ALTERNATE,
    },
    Row {
        case: "a VPC whose range IS the preferred block",
        cluster: "default-cidr-same",
        vpc_cidr: "10.100.0.0/16",
        secondary_cidr: None,
        subnet_cidrs: ["10.100.1.0/24", "10.100.2.0/24"],
        requested: None,
        assigned: ALTERNATE,
    },
    Row {
        case: "a VPC whose range sits INSIDE the preferred block",
        cluster: "default-cidr-inside",
        vpc_cidr: "10.100.8.0/22",
        secondary_cidr: None,
        subnet_cidrs: ["10.100.8.0/24", "10.100.9.0/24"],
        requested: None,
        assigned: ALTERNATE,
    },
    Row {
        case: "a VPC whose range IS the alternate block",
        cluster: "default-cidr-other",
        vpc_cidr: "172.20.0.0/16",
        secondary_cidr: None,
        subnet_cidrs: ["172.20.1.0/24", "172.20.2.0/24"],
        requested: None,
        assigned: PREFERRED,
    },
    Row {
        case: "the default VPC's range, in the alternate block's private range",
        cluster: "default-cidr-default-vpc",
        vpc_cidr: "172.31.0.0/16",
        secondary_cidr: None,
        subnet_cidrs: ["172.31.1.0/24", "172.31.2.0/24"],
        requested: None,
        assigned: PREFERRED,
    },
    Row {
        case: "a VPC whose SECOND associated range is the one in the ten range",
        cluster: "default-cidr-secondary",
        vpc_cidr: "172.16.0.0/16",
        secondary_cidr: Some("10.100.0.0/16"),
        subnet_cidrs: ["172.16.1.0/24", "172.16.2.0/24"],
        requested: None,
        assigned: PREFERRED,
    },
    Row {
        case: "a VPC in the third private range, which excludes neither block",
        cluster: "default-cidr-elsewhere",
        vpc_cidr: "192.168.0.0/16",
        secondary_cidr: None,
        subnet_cidrs: ["192.168.1.0/24", "192.168.2.0/24"],
        requested: None,
        assigned: PREFERRED,
    },
    Row {
        case: "a create that NAMES the other documented block, which it keeps",
        cluster: "named-cidr-alternate",
        vpc_cidr: "10.40.0.0/16",
        secondary_cidr: None,
        subnet_cidrs: ["10.40.1.0/24", "10.40.2.0/24"],
        requested: Some(ALTERNATE),
        assigned: ALTERNATE,
    },
];

#[test]
fn eks_assigns_the_documented_service_cidr_the_vpc_leaves_free() {
    std::thread::Builder::new()
        .name("eks-default-service-cidr".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                // `enable_io` and `enable_time`: creating a cluster opens the
                // core-owned listener its Kubernetes API server answers on, and the
                // clock owes the cluster its `ACTIVE` status.
                .enable_io()
                .enable_time()
                .build()
                .expect("a current-thread runtime");

            for row in ROWS {
                // Setup: the row's VPC and its two subnets, through EC2 itself.
                let created = ec2(
                    &router,
                    &runtime,
                    "CreateVpc",
                    &[("CidrBlock", row.vpc_cidr)],
                );
                assert_eq!(
                    created.status, 200,
                    "case {:?}: CreateVpc {} must succeed, got {created:?}",
                    row.case, row.vpc_cidr
                );
                let vpc_id = element(&created.text, "vpcId");
                if let Some(secondary) = row.secondary_cidr {
                    let associated = ec2(
                        &router,
                        &runtime,
                        "AssociateVpcCidrBlock",
                        &[("VpcId", vpc_id.as_str()), ("CidrBlock", secondary)],
                    );
                    assert_eq!(
                        associated.status, 200,
                        "case {:?}: AssociateVpcCidrBlock {secondary} must succeed, got \
                         {associated:?}",
                        row.case
                    );
                }
                // Each subnet in its OWN Availability Zone: a control plane is placed
                // across at least two zones.
                let zones = [format!("{REGION}a"), format!("{REGION}b")];
                let mut subnets: Vec<String> = Vec::new();
                for (cidr_block, zone) in row.subnet_cidrs.iter().zip(&zones) {
                    let answer = ec2(
                        &router,
                        &runtime,
                        "CreateSubnet",
                        &[
                            ("VpcId", vpc_id.as_str()),
                            ("CidrBlock", cidr_block),
                            ("AvailabilityZone", zone.as_str()),
                        ],
                    );
                    assert_eq!(
                        answer.status, 200,
                        "case {:?}: CreateSubnet {cidr_block} must succeed, got {answer:?}",
                        row.case
                    );
                    subnets.push(element(&answer.text, "subnetId"));
                }

                let mut body = serde_json::json!({
                    "name": row.cluster,
                    "roleArn": role_arn("eksClusterRole"),
                    "resourcesVpcConfig": { "subnetIds": subnets },
                });
                if let Some(requested) = row.requested {
                    body["kubernetesNetworkConfig"] =
                        serde_json::json!({ "serviceIpv4Cidr": requested });
                }
                let answer = eks(&router, &runtime, "POST", "/clusters", Some(body));
                assert_eq!(
                    answer.status, 200,
                    "case {:?}: the create must be served, got {answer:?} ({})",
                    row.case,
                    answer.message()
                );
                let reported =
                    &answer.body["cluster"]["kubernetesNetworkConfig"]["serviceIpv4Cidr"];
                assert_eq!(
                    reported,
                    &serde_json::json!(row.assigned),
                    "case {:?}: CreateCluster must report {}, got {}",
                    row.case,
                    row.assigned,
                    answer.text
                );
                assert!(
                    SERVICE_IPV4_CIDR_BLOCKS.contains(&row.assigned),
                    "case {:?}: the reported block must be one the model documents, got {}",
                    row.case,
                    row.assigned
                );

                // ROUND TRIP: the block is settled at create and read back from the
                // stored cluster, which also reports the VPC it was placed in.
                let read = eks(
                    &router,
                    &runtime,
                    "GET",
                    &format!("/clusters/{}", row.cluster),
                    None,
                );
                assert_eq!(
                    read.status, 200,
                    "case {:?}: the cluster must read back, got {read:?}",
                    row.case
                );
                assert_eq!(
                    read.body["cluster"]["kubernetesNetworkConfig"]["serviceIpv4Cidr"],
                    serde_json::json!(row.assigned),
                    "case {:?}: DescribeCluster must report {}, got {}",
                    row.case,
                    row.assigned,
                    read.text
                );
                assert_eq!(
                    read.body["cluster"]["resourcesVpcConfig"]["vpcId"],
                    serde_json::json!(vpc_id),
                    "case {:?}: the cluster must sit in the VPC its subnets named, got {}",
                    row.case,
                    read.text
                );

                // A LATER read of the same cluster answers with the same block: it is a
                // property of the stored cluster, so no read of it recomputes the choice.
                let read_again = eks(
                    &router,
                    &runtime,
                    "GET",
                    &format!("/clusters/{}", row.cluster),
                    None,
                );
                assert_eq!(
                    read_again.status, 200,
                    "case {:?}: the cluster must read back a second time, got {read_again:?}",
                    row.case
                );
                assert_eq!(
                    read_again.body["cluster"]["kubernetesNetworkConfig"]["serviceIpv4Cidr"],
                    serde_json::json!(row.assigned),
                    "case {:?}: a later DescribeCluster must report {}, got {}",
                    row.case,
                    row.assigned,
                    read_again.text
                );

                // And the deletion projects the record one last time, so the terminal
                // read of the cluster reports the block it was created with.
                let deleted = eks(
                    &router,
                    &runtime,
                    "DELETE",
                    &format!("/clusters/{}", row.cluster),
                    None,
                );
                assert_eq!(
                    deleted.status, 200,
                    "case {:?}: the delete must be served, got {deleted:?} ({})",
                    row.case,
                    deleted.message()
                );
                assert_eq!(
                    deleted.body["cluster"]["kubernetesNetworkConfig"]["serviceIpv4Cidr"],
                    serde_json::json!(row.assigned),
                    "case {:?}: DeleteCluster must report {}, got {}",
                    row.case,
                    row.assigned,
                    deleted.text
                );
            }
        })
        .expect("spawn the eks default-service-cidr thread")
        .join()
        .expect("the eks default-service-cidr thread");
}
