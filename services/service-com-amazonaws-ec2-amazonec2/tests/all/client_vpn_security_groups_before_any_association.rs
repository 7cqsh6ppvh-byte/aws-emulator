// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for applying security groups to a Client VPN endpoint BEFORE any target
//! network is associated with it, driven over the wire the service actually speaks: `ec2Query`,
//! through the crate's shared [`super::ec2_query`] harness.
//!
//! The rule under test: `ApplySecurityGroupsToClientVpnTargetNetwork` applies the groups the
//! request names to the ENDPOINT in the VPC the request names, and having a target network
//! already associated in that VPC is not a precondition of the call — so the groups may be
//! applied while the endpoint is still being provisioned, and an association created
//! afterwards adopts them. What the call still resolves is every resource it names: the
//! endpoint, the VPC, and each group, which has to be a group of that VPC.
//!
//! Each row is a distinct input along what the rule generalises over — how many target
//! networks the endpoint has in the named VPC (none at all, one in another VPC only, one in
//! that VPC), how many groups the call applies, and which resource a refusal row cannot
//! resolve — so no row is the specification.

use std::collections::BTreeSet;

use ec2::ops::types::ClientVpnEndpoint;
use ec2::state::{
    ClientVpnTargetNetworkSpec as TargetNetworkSpec, ComAmazonawsEc2Amazonec2State as Ec2State,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code};
use super::wire::{child_text, document, set_items};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The ec2Query action under test.
const ACTION: &str = "ApplySecurityGroupsToClientVpnTargetNetwork";

/// A Client VPN endpoint id of the form EC2 issues that the account holds no endpoint for.
const UNKNOWN_ENDPOINT: &str = "cvpn-endpoint-00000000000000000";

/// A VPC id of the form EC2 issues that the account holds no VPC for.
const UNKNOWN_VPC: &str = "vpc-00000000000000000";

/// One `(key, value)` request parameter.
fn p(key: &str, value: impl AsRef<str>) -> (String, String) {
    (key.to_string(), value.as_ref().to_string())
}

/// How many target networks the endpoint has when the groups are applied: what the rule has
/// to hold over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Associations {
    /// The endpoint has no target network at all — the state a freshly created endpoint is in.
    None,
    /// The endpoint has one, in a VPC other than the one the request names.
    ElsewhereOnly,
    /// The endpoint has one in the VPC the request names.
    InTheNamedVpc,
}

/// Create one VPC and answer its id.
async fn create_vpc(case: &str, router: &MultiServiceRouter, cidr: &str) -> String {
    let (status, body) = call(router, REGION, "CreateVpc", &[p("CidrBlock", cidr)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateVpc must succeed, got {status} with body {body}"
    );
    element(&body, "vpcId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateVpc reported no vpc: {body}"))
}

/// Create one subnet of `vpc_id` and answer its id.
async fn create_subnet(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    cidr: &str,
) -> String {
    let (status, body) = call(
        router,
        REGION,
        "CreateSubnet",
        &[p("VpcId", vpc_id), p("CidrBlock", cidr)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSubnet must succeed, got {status} with body {body}"
    );
    element(&body, "subnetId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateSubnet reported no subnet: {body}"))
}

/// Create one security group in `vpc_id` and answer its id.
async fn create_group(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    group_name: &str,
) -> String {
    let (status, body) = call(
        router,
        REGION,
        "CreateSecurityGroup",
        &[
            p("GroupName", group_name),
            p("GroupDescription", "a group a Client VPN endpoint may carry"),
            p("VpcId", vpc_id),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSecurityGroup must succeed, got {status} with body {body}"
    );
    element(&body, "groupId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateSecurityGroup reported no group: {body}"))
}

/// Write one Client VPN endpoint the way `CreateClientVpnEndpoint` would, and answer its id.
///
/// SEEDED rather than created over the wire because this suite is about what applying groups
/// requires of the endpoint, not about what a create reads: the store's own writer is what the
/// create itself goes through.
fn seed_endpoint(engine: &engine::InMemoryEngine, description: &str) -> String {
    engine
        .state::<Ec2State>()
        .lock()
        .insert_client_vpn_endpoint(ClientVpnEndpoint {
            description: Some(description.to_string()),
            client_cidr_block: Some("10.100.0.0/22".to_string()),
            ..Default::default()
        })
        .expect("the store must take the Client VPN endpoint")
}

/// Associate one subnet of `vpc_id` with `endpoint_id`, the way
/// `AssociateClientVpnTargetNetwork` would.
fn seed_association(
    engine: &engine::InMemoryEngine,
    endpoint_id: &str,
    vpc_id: &str,
    subnet_id: &str,
) {
    engine
        .state::<Ec2State>()
        .lock()
        .insert_client_vpn_target_network(TargetNetworkSpec {
            client_vpn_endpoint_id: endpoint_id.to_string(),
            target_network_id: Some(subnet_id.to_string()),
            vpc_id: Some(vpc_id.to_string()),
            security_groups: Vec::new(),
            ..Default::default()
        })
        .expect("the store must take the association");
}

/// Apply `groups` to `endpoint_id` in `vpc_id`, as the call's status and body.
async fn apply(
    router: &MultiServiceRouter,
    endpoint_id: &str,
    vpc_id: &str,
    groups: &[String],
) -> (u16, String) {
    let mut params = vec![p("ClientVpnEndpointId", endpoint_id), p("VpcId", vpc_id)];
    for (nth, group) in groups.iter().enumerate() {
        params.push(p(&format!("SecurityGroupId.{}", nth + 1), group));
    }
    call(router, REGION, ACTION, &params).await
}

/// The security groups `DescribeClientVpnEndpoints` reports for one endpoint, as a set.
async fn endpoint_groups(
    case: &str,
    router: &MultiServiceRouter,
    endpoint_id: &str,
) -> BTreeSet<String> {
    let (status, body) = call(
        router,
        REGION,
        "DescribeClientVpnEndpoints",
        &[p("ClientVpnEndpointId.1", endpoint_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeClientVpnEndpoints must succeed, got {status} with body {body}"
    );
    let parsed = document(case, &body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && child_text(*node, "clientVpnEndpointId").is_some())
        .flat_map(|endpoint| set_items(endpoint, "securityGroupIdSet"))
        .filter_map(|item| item.text().map(str::to_string))
        .collect()
}

/// The security groups `DescribeClientVpnTargetNetworks` reports for one endpoint, as a set.
async fn association_groups(
    case: &str,
    router: &MultiServiceRouter,
    endpoint_id: &str,
) -> BTreeSet<String> {
    let (status, body) = call(
        router,
        REGION,
        "DescribeClientVpnTargetNetworks",
        &[p("ClientVpnEndpointId", endpoint_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeClientVpnTargetNetworks must succeed, got {status} with body \
         {body}"
    );
    let parsed = document(case, &body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && child_text(*node, "associationId").is_some())
        .flat_map(|association| set_items(association, "securityGroups"))
        .filter_map(|item| item.text().map(str::to_string))
        .collect()
}

/// Rule: the groups are applied whatever target networks the endpoint has in the VPC the
/// request names — none at all included — and the answer and the endpoint both report exactly
/// the groups the call applied.
#[tokio::test]
async fn the_groups_are_applied_however_many_networks_the_endpoint_has() {
    // `(case, how many networks the endpoint has, how many groups the call applies)`.
    let rows: Vec<(&str, Associations, usize)> = vec![
        ("no target network at all, one group", Associations::None, 1),
        ("no target network at all, three groups", Associations::None, 3),
        (
            "a target network in another VPC only",
            Associations::ElsewhereOnly,
            2,
        ),
        (
            "a target network in the VPC the request names",
            Associations::InTheNamedVpc,
            2,
        ),
    ];

    for (case, associations, group_count) in rows {
        let (router, engine) = super::ec2_query::emulator();
        let vpc_id = create_vpc(case, &router, "10.50.0.0/16").await;
        let subnet_id = create_subnet(case, &router, &vpc_id, "10.50.1.0/24").await;
        let other_vpc = create_vpc(case, &router, "10.51.0.0/16").await;
        let other_subnet = create_subnet(case, &router, &other_vpc, "10.51.1.0/24").await;
        let endpoint_id = seed_endpoint(&engine, "the endpoint under test");
        match associations {
            Associations::None => {}
            Associations::ElsewhereOnly => {
                seed_association(&engine, &endpoint_id, &other_vpc, &other_subnet);
            }
            Associations::InTheNamedVpc => {
                seed_association(&engine, &endpoint_id, &vpc_id, &subnet_id);
            }
        }
        let mut applied: Vec<String> = Vec::new();
        for nth in 0..group_count {
            applied.push(create_group(case, &router, &vpc_id, &format!("applied-{nth}")).await);
        }

        let (status, body) = apply(&router, &endpoint_id, &vpc_id, &applied).await;
        assert_eq!(
            status, 200,
            "case {case:?}: applying groups must succeed, got {status} with body {body}"
        );
        let wanted: BTreeSet<String> = applied.iter().cloned().collect();
        let answered: BTreeSet<String> = super::ec2_query::elements(&body, "item")
            .into_iter()
            .collect();
        assert_eq!(
            answered, wanted,
            "case {case:?}: the answer must echo the applied groups, got {answered:?} in {body}"
        );
        let on_the_endpoint = endpoint_groups(case, &router, &endpoint_id).await;
        assert_eq!(
            on_the_endpoint, wanted,
            "case {case:?}: the endpoint must report exactly the applied groups, got \
             {on_the_endpoint:?}"
        );
        if associations == Associations::InTheNamedVpc {
            let on_the_association = association_groups(case, &router, &endpoint_id).await;
            assert_eq!(
                on_the_association, wanted,
                "case {case:?}: the association in that VPC must report the applied groups, got \
                 {on_the_association:?}"
            );
        }
    }
}

/// Rule: the groups applied before any association belong to the endpoint, so the association
/// created afterwards adopts them — the order a caller that provisions an endpoint and then
/// associates its subnet follows.
#[tokio::test]
async fn an_association_created_afterwards_adopts_the_applied_groups() {
    let case = "apply, then associate";
    let (router, engine) = super::ec2_query::emulator();
    let vpc_id = create_vpc(case, &router, "10.60.0.0/16").await;
    let subnet_id = create_subnet(case, &router, &vpc_id, "10.60.1.0/24").await;
    let endpoint_id = seed_endpoint(&engine, "the endpoint under test");
    let applied = vec![create_group(case, &router, &vpc_id, "applied-before").await];

    let (status, body) = apply(&router, &endpoint_id, &vpc_id, &applied).await;
    assert_eq!(
        status, 200,
        "case {case:?}: applying groups before any association must succeed, got {status} with \
         body {body}"
    );
    assert!(
        association_groups(case, &router, &endpoint_id)
            .await
            .is_empty(),
        "case {case:?}: no association exists yet, so none may report groups"
    );

    let (status, body) = call(
        &router,
        REGION,
        "AssociateClientVpnTargetNetwork",
        &[
            p("ClientVpnEndpointId", &endpoint_id),
            p("SubnetId", &subnet_id),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: AssociateClientVpnTargetNetwork must succeed, got {status} with body \
         {body}"
    );
    let wanted: BTreeSet<String> = applied.iter().cloned().collect();
    let on_the_association = association_groups(case, &router, &endpoint_id).await;
    assert_eq!(
        on_the_association, wanted,
        "case {case:?}: the new association must adopt the groups applied to the endpoint, got \
         {on_the_association:?}"
    );
}

/// Rule: every resource the request names is still resolved — a request naming one the account
/// does not hold, or a group of another VPC, applies nothing.
#[tokio::test]
async fn a_request_naming_a_resource_the_account_does_not_hold_is_refused() {
    let case = "apply refusals";
    let (router, engine) = super::ec2_query::emulator();
    let vpc_id = create_vpc(case, &router, "10.70.0.0/16").await;
    let other_vpc = create_vpc(case, &router, "10.71.0.0/16").await;
    let group = create_group(case, &router, &vpc_id, "in-the-right-vpc").await;
    let elsewhere = create_group(case, &router, &other_vpc, "in-another-vpc").await;
    let endpoint_id = seed_endpoint(&engine, "the endpoint under test");

    // `(case, the endpoint named, the VPC named, the groups named, the code expected)`.
    let rows: Vec<(&str, &str, &str, Vec<String>, &str)> = vec![
        (
            "an endpoint the account holds none under",
            UNKNOWN_ENDPOINT,
            vpc_id.as_str(),
            vec![group.clone()],
            "InvalidClientVpnEndpointId.NotFound",
        ),
        (
            "a VPC the account does not hold",
            endpoint_id.as_str(),
            UNKNOWN_VPC,
            vec![group.clone()],
            "InvalidVpcID.NotFound",
        ),
        (
            "a security group of another VPC",
            endpoint_id.as_str(),
            vpc_id.as_str(),
            vec![elsewhere.clone()],
            "InvalidGroup.NotFound",
        ),
        (
            "a security group the account does not hold",
            endpoint_id.as_str(),
            vpc_id.as_str(),
            vec!["sg-00000000000000000".to_string()],
            "InvalidGroup.NotFound",
        ),
        (
            "no security group at all",
            endpoint_id.as_str(),
            vpc_id.as_str(),
            Vec::new(),
            "MissingParameter",
        ),
    ];

    for (label, endpoint, vpc, groups, code_wanted) in rows {
        let (status, body) = apply(&router, endpoint, vpc, &groups).await;
        assert_eq!(
            status, 400,
            "case {label:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, code_wanted,
            "case {label:?}: expected {code_wanted}, got {code:?} in {body}"
        );
        let on_the_endpoint = endpoint_groups(label, &router, &endpoint_id).await;
        assert!(
            on_the_endpoint.is_empty(),
            "case {label:?}: a refused call must apply nothing, got {on_the_endpoint:?}"
        );
    }
}
