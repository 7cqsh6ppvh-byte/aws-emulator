// SPDX-License-Identifier: CC0-1.0

//! Every security group an Amazon EKS cluster's `resourcesVpcConfig` names has to be a
//! security group the account actually holds.
//!
//! The RULE: `securityGroupIds` names the groups applied to "the cross-account elastic
//! network interfaces that Amazon EKS creates" in the cluster's subnets
//! (`VpcConfigRequest$securityGroupIds`), and a security group is Amazon EC2's resource,
//! so an id EC2 resolves no group for names nothing that could govern an interface. A
//! call carrying one is refused 400 `InvalidParameterException` with the sentence Amazon
//! EKS states for it — `The security group '<id>' does not exist` — and nothing is
//! created or started: the refused create leaves no cluster, so a read of that name
//! answers `ResourceNotFoundException`. The id is EC2's to resolve rather than this
//! test's to recognise, so a group that was created and then DELETED is refused exactly
//! as an id nothing ever minted is, and the refusal is decided BEFORE the networks of the
//! groups that do exist are compared (`eks_security_group_vpc_membership` pins that
//! second reading).
//!
//! It holds on both operations that carry the member: `CreateCluster`, and
//! `UpdateClusterConfig`, where an id the account holds no group for is the request's own
//! bad value rather than a fact about the cluster being changed, so it is that same
//! invalid parameter.
//!
//! An update whose ids the account DOES hold is accepted, and a cluster update is
//! ASYNCHRONOUS — "Cluster updates are asynchronous... During an update, the cluster
//! status moves to UPDATING... When the update is complete... the cluster status moves to
//! Active" (`UpdateClusterConfig`) — so the groups it names are what the cluster reports
//! once that update has COMPLETED, and until then the cluster reports the configuration
//! it already carried. This suite therefore LOOKS for that completion instead of reading
//! the cluster at an instant of its own.
//!
//! The rule needs EKS and EC2 on one engine, which is why this suite lives here rather
//! than in the EKS crate: only EC2 can say whether the account holds a group of an id.
//!
//! The table spans what the rule generalises over: how many groups a request names (one,
//! two, the five the member allows), which of EC2's two id forms an unknown id is written
//! in (8 and 17 hex digits), where the unknown id sits in the list, how many unknown ids
//! there are, whether the same unknown id is repeated, whether the unknown id sits beside
//! a group of another VPC, and whether it is an id nothing minted or one EC2 deleted.
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so it is built — and
//! the requests driven — on a sized thread.
//!
//! The request harness is the test crate's own: `eks_wire` for the drivers and the answer,
//! `query_wire` for the XML readers.

use std::sync::Arc;
use std::time::Duration;

use aws_emulator_router::{build_router, InMemoryEngine};
use smithy_server_runtime::MultiServiceRouter;

use crate::eks_wire::{ec2, eks, role_arn, REGION};
use crate::query_wire::{element, elements};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// How long one look at a cluster's status waits before looking again.
const POLL_WAIT: Duration = Duration::from_millis(100);

/// How many times a poll looks before it gives up — a deadline far above the span the
/// service owes a new cluster, so a loaded host still sees it reached.
const POLL_ATTEMPTS: usize = 300;

/// How many security groups the member allows: "You can specify up to five security
/// groups" (`CreateClusterRequest$resourcesVpcConfig`).
const MAX_SECURITY_GROUPS: usize = 5;

/// An id of EC2's longer security-group form (`sg-` and 17 hex digits) that nothing in
/// this suite mints, so the account holds no group for it. The setup checks that with
/// EC2 itself rather than assuming it.
const UNKNOWN_LONG: &str = "sg-0fedcba987654321f";

/// A SECOND unknown id of that same form, so a row can name two of them and show which
/// one the refusal reports.
const UNKNOWN_OTHER: &str = "sg-0abcdef0123456789";

/// An unknown id of EC2's shorter, pre-longer-id form (`sg-` and 8 hex digits), which is
/// as well-formed as the long one and names just as little.
const UNKNOWN_SHORT: &str = "sg-12ab34cd";

/// Which security group a row names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    /// One of the groups this suite created in the cluster's own VPC, by index.
    Own(usize),
    /// The group this suite created in a SECOND VPC: a group that exists, in a network
    /// the cluster is not in.
    OtherVpc,
    /// The long-form id nothing holds ([`UNKNOWN_LONG`]).
    UnknownLong,
    /// The other long-form id nothing holds ([`UNKNOWN_OTHER`]).
    UnknownOther,
    /// The short-form id nothing holds ([`UNKNOWN_SHORT`]).
    UnknownShort,
    /// A group this suite created in the cluster's own VPC and then DELETED in EC2, so
    /// its id is well-formed, was once a group's, and resolves to nothing now.
    Deleted,
}

/// One row: the groups a create's `resourcesVpcConfig` names, and the group whose
/// absence the refusal must report — `None` where Amazon EKS serves the create.
struct Row {
    case: &'static str,
    cluster: &'static str,
    groups: &'static [Group],
    unknown: Option<Group>,
}

const ROWS: &[Row] = &[
    Row {
        case: "one group of the cluster's own VPC",
        cluster: "sg-exists-one",
        groups: &[Group::Own(0)],
        unknown: None,
    },
    Row {
        case: "the five groups the member allows, all of them held by the account",
        cluster: "sg-exists-five",
        groups: &[
            Group::Own(0),
            Group::Own(1),
            Group::Own(2),
            Group::Own(3),
            Group::Own(4),
        ],
        unknown: None,
    },
    Row {
        case: "a well-formed long-form id the account holds no group for",
        cluster: "sg-unknown-long",
        groups: &[Group::UnknownLong],
        unknown: Some(Group::UnknownLong),
    },
    Row {
        case: "an unknown id in EC2's shorter eight-digit form",
        cluster: "sg-unknown-short",
        groups: &[Group::UnknownShort],
        unknown: Some(Group::UnknownShort),
    },
    Row {
        case: "an unknown id listed after a group that exists",
        cluster: "sg-unknown-last",
        groups: &[Group::Own(1), Group::UnknownLong],
        unknown: Some(Group::UnknownLong),
    },
    Row {
        case: "an unknown id listed before a group that exists",
        cluster: "sg-unknown-first",
        groups: &[Group::UnknownShort, Group::Own(2)],
        unknown: Some(Group::UnknownShort),
    },
    Row {
        case: "two unknown ids: the first one in list order is reported",
        cluster: "sg-unknown-both",
        groups: &[Group::UnknownOther, Group::UnknownLong],
        unknown: Some(Group::UnknownOther),
    },
    Row {
        case: "the same unknown id listed twice",
        cluster: "sg-unknown-twice",
        groups: &[Group::UnknownLong, Group::UnknownLong],
        unknown: Some(Group::UnknownLong),
    },
    Row {
        case: "an unknown id beside a group of another VPC, which is reported first",
        cluster: "sg-unknown-before-other-vpc",
        groups: &[Group::OtherVpc, Group::UnknownLong],
        unknown: Some(Group::UnknownLong),
    },
    Row {
        case: "a group EC2 deleted after it was created",
        cluster: "sg-unknown-deleted",
        groups: &[Group::Own(3), Group::Deleted],
        unknown: Some(Group::Deleted),
    },
    Row {
        case: "five groups, the last of them unknown",
        cluster: "sg-unknown-of-five",
        groups: &[
            Group::Own(0),
            Group::Own(1),
            Group::Own(2),
            Group::Own(3),
            Group::UnknownLong,
        ],
        unknown: Some(Group::UnknownLong),
    },
];

/// The VPC id and the subnet ids of one of the account's networks.
#[derive(Debug, Clone)]
struct Placement {
    vpc_id: String,
    subnets: Vec<String>,
}

/// The sentence Amazon EKS refuses an id it holds no security group for with: fixed text
/// around the id the request named.
fn refusal(group_id: &str) -> String {
    format!("The security group '{group_id}' does not exist")
}

/// The sentence a read of a cluster that does not exist answers with.
fn not_found(cluster: &str) -> String {
    format!("No cluster found for name: {cluster}.")
}

/// Create a VPC with `subnet_cidrs` subnets of its own, through EC2 itself.
fn network(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    vpc_cidr: &str,
    subnet_cidrs: &[&str],
) -> Placement {
    let created = ec2(router, runtime, "CreateVpc", &[("CidrBlock", vpc_cidr)]);
    assert_eq!(
        created.status, 200,
        "setup: CreateVpc {vpc_cidr} must succeed, got {created:?}"
    );
    let vpc_id = element(&created.text, "vpcId");
    let mut subnets = Vec::new();
    // Each in its OWN Availability Zone: a control plane is placed across at least two
    // zones, so a cluster cannot be created in a VPC whose subnets share one. EC2 chooses
    // a zone for a subnet that names none and "we do not necessarily select a different
    // zone for each subnet", so the zone is named here, one per subnet in order.
    for (index, cidr_block) in subnet_cidrs.iter().enumerate() {
        let zone = format!(
            "{REGION}{}",
            char::from(b'a' + u8::try_from(index).unwrap_or(0))
        );
        let answer = ec2(
            router,
            runtime,
            "CreateSubnet",
            &[
                ("VpcId", vpc_id.as_str()),
                ("CidrBlock", cidr_block),
                ("AvailabilityZone", zone.as_str()),
            ],
        );
        assert_eq!(
            answer.status, 200,
            "setup: CreateSubnet {cidr_block} must succeed, got {answer:?}"
        );
        subnets.push(element(&answer.text, "subnetId"));
    }
    Placement { vpc_id, subnets }
}

/// Create one security group named `group_name` in `vpc_id`, through EC2 itself, and
/// answer the id EC2 minted for it.
fn security_group(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    vpc_id: &str,
    group_name: &str,
) -> String {
    let created = ec2(
        router,
        runtime,
        "CreateSecurityGroup",
        &[
            ("VpcId", vpc_id),
            ("GroupName", group_name),
            ("GroupDescription", "a security group of one VPC"),
        ],
    );
    assert_eq!(
        created.status, 200,
        "setup: CreateSecurityGroup {group_name} must succeed, got {created:?}"
    );
    element(&created.text, "groupId")
}

/// How many security groups EC2 reports for `group_id` — the question the rule is
/// grounded in, asked of EC2 the way a client asks it (the `group-id` filter of
/// `DescribeSecurityGroups`).
fn groups_held(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    group_id: &str,
) -> usize {
    let described = ec2(
        router,
        runtime,
        "DescribeSecurityGroups",
        &[("Filter.1.Name", "group-id"), ("Filter.1.Value.1", group_id)],
    );
    assert_eq!(
        described.status, 200,
        "setup: DescribeSecurityGroups {group_id} must succeed, got {described:?}"
    );
    elements(&described.text, "groupId").len()
}

/// Wait for the `CREATING` -> `ACTIVE` move the clock owes a new cluster to be
/// materialised by a read, which is what `UpdateClusterConfig` needs before it takes a
/// change.
fn wait_until_active(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    cluster: &str,
) {
    for _ in 0..POLL_ATTEMPTS {
        let read = eks(router, runtime, "GET", &format!("/clusters/{cluster}"), None);
        assert_eq!(
            read.status, 200,
            "case {case:?}: the cluster must be readable, got {read:?}"
        );
        if read.body["cluster"]["status"] == serde_json::json!("ACTIVE") {
            return;
        }
        std::thread::sleep(POLL_WAIT);
    }
    panic!("case {case:?}: the cluster never reached ACTIVE");
}

/// Look again until the cluster reports `expected` as its `securityGroupIds`, and answer the
/// read that found them.
///
/// A cluster update is asynchronous — "Cluster updates are asynchronous... During an update,
/// the cluster status moves to UPDATING... When the update is complete... the cluster status
/// moves to Active" (`UpdateClusterConfig`) — so the configuration an accepted update puts in
/// force is reported once the move the clock owes that update has been materialised, and until
/// then the cluster reports the configuration it already carried. Materialising happens on
/// whichever reporting call finds the instant passed, so the CONDITION is what is waited for,
/// on the same cadence and the same generous deadline as the activation above, rather than one
/// look taken at an instant this test picks.
fn wait_for_security_groups(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    cluster: &str,
    expected: &serde_json::Value,
) -> serde_json::Value {
    let mut last = serde_json::Value::Null;
    for _ in 0..POLL_ATTEMPTS {
        let read = eks(router, runtime, "GET", &format!("/clusters/{cluster}"), None);
        assert_eq!(
            read.status, 200,
            "case {case:?}: the cluster must be readable, got {read:?}"
        );
        if read.body["cluster"]["resourcesVpcConfig"]["securityGroupIds"] == *expected {
            return read.body;
        }
        last = read.body;
        std::thread::sleep(POLL_WAIT);
    }
    panic!("case {case:?}: the cluster never reported the security groups {expected}; it last reported {last}");
}

#[test]
fn eks_refuses_a_security_group_id_the_account_holds_no_group_for() {
    std::thread::Builder::new()
        .name("eks-security-group-existence".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                // `enable_io` and `enable_time`: creating a cluster opens the
                // core-owned listener its Kubernetes API server answers on, and the
                // clock owes the cluster its `ACTIVE` status. Without the IO driver
                // that bind panics inside the task the service opens it on, once per
                // cluster, which is noise this suite's answers are read through.
                .enable_io()
                .enable_time()
                .build()
                .expect("a current-thread runtime");

            // ---------------------------------------------------------------
            // Setup, all of it through EC2 itself: the cluster's own VPC with
            // subnets in two zones and the five groups one row names, a second
            // VPC with a group of its own, and a group of the first VPC that is
            // then deleted.
            // ---------------------------------------------------------------
            let own = network(
                &router,
                &runtime,
                "10.41.0.0/16",
                &["10.41.1.0/24", "10.41.2.0/24"],
            );
            let other = network(
                &router,
                &runtime,
                "10.42.0.0/16",
                &["10.42.1.0/24", "10.42.2.0/24"],
            );
            let own_groups: Vec<String> = (0..MAX_SECURITY_GROUPS)
                .map(|index| {
                    security_group(
                        &router,
                        &runtime,
                        &own.vpc_id,
                        &format!("eks-exists-{index}"),
                    )
                })
                .collect();
            let other_group = security_group(&router, &runtime, &other.vpc_id, "eks-other-vpc-0");
            let deleted_group = security_group(&router, &runtime, &own.vpc_id, "eks-deleted-0");
            let deleted = ec2(
                &router,
                &runtime,
                "DeleteSecurityGroup",
                &[("GroupId", deleted_group.as_str())],
            );
            assert_eq!(
                deleted.status, 200,
                "setup: DeleteSecurityGroup must succeed, got {deleted:?}"
            );

            // The ids the rule is about resolve to NOTHING in EC2, and the ones
            // the control rows name resolve to a group: both read out of EC2
            // rather than assumed here.
            for unknown in [
                UNKNOWN_LONG.to_string(),
                UNKNOWN_OTHER.to_string(),
                UNKNOWN_SHORT.to_string(),
                deleted_group.clone(),
            ] {
                let held = groups_held(&router, &runtime, &unknown);
                assert_eq!(
                    held, 0,
                    "setup: EC2 must hold no group for {unknown:?}, got {held} of them"
                );
            }
            for existing in own_groups.iter().chain(std::iter::once(&other_group)) {
                let held = groups_held(&router, &runtime, existing);
                assert_eq!(
                    held, 1,
                    "setup: EC2 must hold the group {existing:?}, got {held} of them"
                );
            }

            let group_id = |group: Group| -> String {
                match group {
                    Group::Own(index) => own_groups
                        .get(index)
                        .expect("every row names a group the setup created")
                        .clone(),
                    Group::OtherVpc => other_group.clone(),
                    Group::UnknownLong => UNKNOWN_LONG.to_string(),
                    Group::UnknownOther => UNKNOWN_OTHER.to_string(),
                    Group::UnknownShort => UNKNOWN_SHORT.to_string(),
                    Group::Deleted => deleted_group.clone(),
                }
            };

            // ---------------------------------------------------------------
            // RULE, on CreateCluster: an id EC2 holds no group for is refused,
            // and nothing is created for it.
            // ---------------------------------------------------------------
            for row in ROWS {
                let groups: Vec<String> =
                    row.groups.iter().map(|group| group_id(*group)).collect();
                let answer = eks(
                    &router,
                    &runtime,
                    "POST",
                    "/clusters",
                    Some(serde_json::json!({
                        "name": row.cluster,
                        "roleArn": role_arn("eksClusterRole"),
                        "resourcesVpcConfig": {
                            "subnetIds": own.subnets,
                            "securityGroupIds": groups,
                        },
                    })),
                );
                let read = eks(
                    &router,
                    &runtime,
                    "GET",
                    &format!("/clusters/{}", row.cluster),
                    None,
                );
                match row.unknown {
                    None => {
                        assert_eq!(
                            answer.status, 200,
                            "case {:?}: groups the account holds must be served, got \
                             {answer:?}",
                            row.case
                        );
                        assert_eq!(
                            read.status, 200,
                            "case {:?}: the cluster must read back, got {read:?}",
                            row.case
                        );
                        assert_eq!(
                            read.body["cluster"]["resourcesVpcConfig"]["securityGroupIds"],
                            serde_json::json!(groups),
                            "case {:?}: the cluster must report the groups it was created \
                             with, got {}",
                            row.case,
                            read.text
                        );
                    }
                    Some(unknown) => {
                        assert_eq!(
                            (answer.status, answer.error_type.as_deref()),
                            (400, Some("InvalidParameterException")),
                            "case {:?}: an id the account holds no security group for must \
                             be refused 400 InvalidParameterException, got {answer:?}",
                            row.case
                        );
                        let expected = refusal(&group_id(unknown));
                        assert_eq!(
                            answer.message(),
                            expected,
                            "case {:?}: expected message {expected:?}, got {:?}",
                            row.case,
                            answer.message()
                        );
                        assert_eq!(
                            (read.status, read.error_type.as_deref()),
                            (404, Some("ResourceNotFoundException")),
                            "case {:?}: a refused create must leave no cluster, got \
                             {read:?}",
                            row.case
                        );
                        let absent = not_found(row.cluster);
                        assert_eq!(
                            read.message(),
                            absent,
                            "case {:?}: expected message {absent:?}, got {:?}",
                            row.case,
                            read.message()
                        );
                    }
                }
            }

            // ---------------------------------------------------------------
            // The SAME rule on UpdateClusterConfig: an id the account holds no
            // group for is the request's own bad value, so it is that same
            // invalid parameter, and it starts no update. A group the account
            // DOES hold, in the cluster's own VPC, is taken.
            // ---------------------------------------------------------------
            let cluster = "sg-exists-update";
            let created = eks(
                &router,
                &runtime,
                "POST",
                "/clusters",
                Some(serde_json::json!({
                    "name": cluster,
                    "roleArn": role_arn("eksClusterRole"),
                    "resourcesVpcConfig": { "subnetIds": own.subnets },
                })),
            );
            assert_eq!(
                created.status, 200,
                "setup: the cluster an update changes must be created, got {created:?}"
            );
            wait_until_active(&router, &runtime, "the update's cluster", cluster);

            let update_uri = format!("/clusters/{cluster}/update-config");
            let case = "an update naming an id the account holds no group for";
            let refused = eks(
                &router,
                &runtime,
                "POST",
                &update_uri,
                Some(serde_json::json!({
                    "resourcesVpcConfig": { "securityGroupIds": [UNKNOWN_LONG] },
                })),
            );
            assert_eq!(
                (refused.status, refused.error_type.as_deref()),
                (400, Some("InvalidParameterException")),
                "case {case:?}: must be refused 400 InvalidParameterException, got {refused:?}"
            );
            let expected = refusal(UNKNOWN_LONG);
            assert_eq!(
                refused.message(),
                expected,
                "case {case:?}: expected message {expected:?}, got {:?}",
                refused.message()
            );
            let unchanged = eks(&router, &runtime, "GET", &format!("/clusters/{cluster}"), None);
            assert_eq!(
                unchanged.body["cluster"]["status"],
                serde_json::json!("ACTIVE"),
                "case {case:?}: a refused update must start none, got {}",
                unchanged.text
            );

            // Groups the account DOES hold, in the cluster's own VPC, are taken — one of
            // them and then two of them, so what the update writes is the LIST the
            // request named and not a fact about a single group.
            for (case, named) in [
                (
                    "an update naming one group the account holds, in the cluster's VPC",
                    vec![own_groups[0].clone()],
                ),
                (
                    "an update naming two groups the account holds, in the cluster's VPC",
                    vec![own_groups[1].clone(), own_groups[2].clone()],
                ),
            ] {
                let accepted = eks(
                    &router,
                    &runtime,
                    "POST",
                    &update_uri,
                    Some(serde_json::json!({
                        "resourcesVpcConfig": { "securityGroupIds": named },
                    })),
                );
                assert_eq!(
                    accepted.status, 200,
                    "case {case:?}: must be served, got {accepted:?}"
                );
                // What says the update was TAKEN is the update the call reported, read
                // back as the cluster's own, and the configuration the cluster carries
                // ONCE THE UPDATE HAS COMPLETED: "Cluster updates are asynchronous...
                // During an update, the cluster status moves to UPDATING... When the
                // update is complete... the cluster status moves to Active"
                // (`UpdateClusterConfig`), so a read of the CLUSTER reports that transient
                // status rather than hiding it, and the configuration the completion
                // writes is observed by looking again until the move the clock owes it has
                // been materialised — never by waiting a fixed span for it.
                let update_id = accepted.body["update"]["id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                assert!(
                    !update_id.is_empty(),
                    "case {case:?}: the accepted update must report an id, got {}",
                    accepted.text
                );
                assert_eq!(
                    accepted.body["update"]["status"],
                    serde_json::json!("InProgress"),
                    "case {case:?}: the accepting call reports the update it started in \
                     flight, got {}",
                    accepted.text
                );
                // The read that FOLLOWS the accepted update sees the cluster UNDER it:
                // Amazon EKS states the status a cluster carries while an update runs as one
                // its clients read, so a read of the CLUSTER reports it rather than hiding
                // it.
                let under_update =
                    eks(&router, &runtime, "GET", &format!("/clusters/{cluster}"), None);
                assert_eq!(
                    under_update.body["cluster"]["status"],
                    serde_json::json!("UPDATING"),
                    "case {case:?}: the cluster is reported under the update it took, got {}",
                    under_update.text
                );
                // The update the accepting call reported is the cluster's OWN update.
                let described = eks(
                    &router,
                    &runtime,
                    "GET",
                    &format!("/clusters/{cluster}/updates/{update_id}"),
                    None,
                );
                assert_eq!(
                    (described.status, described.body["update"]["id"].as_str()),
                    (200, Some(update_id.as_str())),
                    "case {case:?}: the update the call reported must be the cluster's \
                     own, got {described:?}"
                );
                // The read that found them is the cluster's SETTLED record: completing a
                // control-plane update writes the configuration it carried and hands the
                // cluster back to the status it was taken from, so the same read reports
                // `ACTIVE` ("When the update is complete... the cluster status moves to
                // Active", `UpdateClusterConfig`).
                let settled = wait_for_security_groups(
                    &router,
                    &runtime,
                    case,
                    cluster,
                    &serde_json::json!(named),
                );
                assert_eq!(
                    settled["cluster"]["status"],
                    serde_json::json!("ACTIVE"),
                    "case {case:?}: the completed update must hand the cluster back to \
                     ACTIVE, got {settled}"
                );
            }
        })
        .expect("spawn the eks security-group-existence thread")
        .join()
        .expect("the eks security-group-existence thread");
}
