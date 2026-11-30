// SPDX-License-Identifier: CC0-1.0

//! The IPAM POOL a load balancer draws its addresses from, resolved against the service that
//! owns it: two services, one fact.
//!
//! RULE: a write that records an IPAM pool on a load balancer — `ModifyIpPools` for the pool
//! that replaces the one it carries, `CreateLoadBalancer` for the pool it starts with —
//! records only a pool the account HOLDS and that has a CIDR provisioned to it. An IPAM pool
//! is Amazon EC2's resource (`IpamPools$Ipv4IpamPoolId`, "the ID of the IPAM pool") and the
//! addresses a load balancer's network interfaces take come out of the ranges provisioned to
//! it, so a value that service holds no pool for, and a pool it reports no provisioned range
//! for, are both refused and nothing is recorded on the load balancer. A load balancer ARN
//! this service holds nothing for is the modelled `LoadBalancerNotFound`, which is decided
//! before the pool is looked at.
//!
//! Only the assembled router can pin this: the pool is created, and its range provisioned,
//! through Amazon EC2's OWN API, which is the seam the load balancing service reads it over.
//!
//! The rows span what the rule generalises over: a pool nothing created, a pool with nothing
//! provisioned to it, and the same pool once a range has been provisioned — read through both
//! writes that take one.

use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use crate::elbv2_target_group_write_authorization::{
    as_account, elbv2, error_code, form, router, send, ACCOUNT_KEY, REGION,
};
use crate::query_wire::{element, elements, opt_element};

/// The ec2Query API version every call below carries.
const EC2_VERSION: &str = "2016-11-15";

/// The awsQuery code this service refuses a value it cannot accept with, for a rule its model
/// declares no error shape for.
const VALIDATION_ERROR: &str = "ValidationError";

/// The modelled refusal for a load balancer ARN this service holds nothing for.
const LOAD_BALANCER_NOT_FOUND: &str = "LoadBalancerNotFound";

/// The network the load balancer below is placed in.
const VPC_BLOCK: &str = "10.90.0.0/16";
const SUBNET_BLOCKS: [(&str, &str); 2] = [
    ("10.90.1.0/24", "us-east-1a"),
    ("10.90.2.0/24", "us-east-1b"),
];

/// The range provisioned to the pool once a row asks for it.
const POOL_CIDR: &str = "10.91.0.0/16";

/// The `IpamPoolCidrState` a range reaches once its provisioning has settled.
const PROVISIONED: &str = "provisioned";

/// How long a poll keeps looking for the condition it waits on, and how often it looks.
///
/// Generous on purpose: the deadline is only here so that a failure is a failure rather than
/// a hang, and the loop waits for the CONDITION, so machine load decides how long it takes
/// and never whether it passes.
const DEADLINE: Duration = Duration::from_secs(90);
const POLL: Duration = Duration::from_millis(100);

/// One ec2Query call made as the account, which must succeed; answers its body.
async fn ec2(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let (status, body) = send(router, ACCOUNT_KEY, "ec2", form(action, EC2_VERSION, params)).await;
    assert_eq!(
        status, 200,
        "setup: EC2 {action} must succeed, got {status} with body {body}"
    );
    body
}

/// An internal Application Load Balancer over two subnets of a VPC this suite creates;
/// answers its ARN.
async fn given_load_balancer(router: &MultiServiceRouter, name: &str) -> String {
    let vpc = element(
        &ec2(router, "CreateVpc", &[("CidrBlock", VPC_BLOCK)]).await,
        "vpcId",
    );
    let mut subnets = Vec::new();
    for (block, zone) in SUBNET_BLOCKS {
        let created = ec2(
            router,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", block),
                ("AvailabilityZone", zone),
            ],
        )
        .await;
        subnets.push(element(&created, "subnetId"));
    }
    let created = as_account(
        router,
        "CreateLoadBalancer",
        &[
            ("Name", name),
            ("Scheme", "internal"),
            ("Subnets.member.1", subnets[0].as_str()),
            ("Subnets.member.2", subnets[1].as_str()),
        ],
    )
    .await;
    element(&created, "LoadBalancerArn")
}

/// An IPAM pool of the account with nothing provisioned to it, created through Amazon EC2's
/// own API; answers the pool id that service minted.
async fn given_pool(router: &MultiServiceRouter) -> String {
    let ipam = ec2(router, "CreateIpam", &[]).await;
    let scope = element(&ipam, "privateDefaultScopeId");
    let created = ec2(
        router,
        "CreateIpamPool",
        &[("IpamScopeId", scope.as_str()), ("AddressFamily", "ipv4")],
    )
    .await;
    element(&created, "ipamPoolId")
}

/// Provision [`POOL_CIDR`] to `pool` and wait until Amazon EC2 reports it provisioned, which
/// is the state that makes the pool one addresses can be allocated out of.
async fn provision(router: &MultiServiceRouter, pool: &str) {
    ec2(
        router,
        "ProvisionIpamPoolCidr",
        &[("IpamPoolId", pool), ("Cidr", POOL_CIDR)],
    )
    .await;
    let deadline = Instant::now() + DEADLINE;
    loop {
        let reported = ec2(router, "GetIpamPoolCidrs", &[("IpamPoolId", pool)]).await;
        if elements(&reported, "state").iter().any(|state| state == PROVISIONED) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup: EC2 never reported the range {POOL_CIDR} provisioned to {pool}, last \
             answer {reported}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// One `CreateLoadBalancer` naming the IPAM pool `pool`, placed in `subnets`; answers the
/// status and body, since what a row is about is whether the create is served at all.
async fn create_with_pool(
    router: &MultiServiceRouter,
    name: &str,
    pool: &str,
    subnets: &[String],
) -> (u16, String) {
    elbv2(
        router,
        ACCOUNT_KEY,
        "CreateLoadBalancer",
        &[
            ("Name", name),
            ("Scheme", "internal"),
            ("Subnets.member.1", subnets[0].as_str()),
            ("Subnets.member.2", subnets[1].as_str()),
            ("IpamPools.Ipv4IpamPoolId", pool),
        ],
    )
    .await
}

/// The `Ipv4IpamPoolId` the load balancer `arn` reports, read back where a client reads it.
async fn reported_pool(router: &MultiServiceRouter, arn: &str) -> Option<String> {
    let described = as_account(
        router,
        "DescribeLoadBalancers",
        &[("LoadBalancerArns.member.1", arn)],
    )
    .await;
    opt_element(&described, "Ipv4IpamPoolId")
}

#[tokio::test]
async fn an_ip_pool_is_recorded_only_when_ec2_holds_it_with_a_provisioned_range() {
    let router = router();
    let load_balancer = given_load_balancer(&router, "ip-pool-probe-alb").await;
    let pool = given_pool(&router).await;

    // A load balancer ARN this service holds nothing for is refused before the pool is
    // looked at, whatever pool the request names.
    let absent = format!(
        "arn:aws:elasticloadbalancing:{REGION}:000000000000:loadbalancer/app/ip-pool-absent/0123456789abcdef"
    );
    let (status, body) = elbv2(
        &router,
        ACCOUNT_KEY,
        "ModifyIpPools",
        &[
            ("LoadBalancerArn", absent.as_str()),
            ("IpamPools.Ipv4IpamPoolId", pool.as_str()),
        ],
    )
    .await;
    let code = error_code(&body);
    assert_eq!(
        (status, code.as_str()),
        (400, LOAD_BALANCER_NOT_FOUND),
        "case a load balancer nothing holds: expected 400 {LOAD_BALANCER_NOT_FOUND}, got \
         {status} with body {body}"
    );

    // (case, the pool the write names)
    //
    // Both rows are refusals, for the two different things EC2 establishes: it holds no pool
    // under the id at all, or it holds the pool with no range provisioned to it. The second
    // becomes the served case below, once a range is provisioned — which is the only
    // difference between them.
    let unheld = "ipam-pool-00000000000000109";
    let rows: [(&str, &str); 2] = [
        ("a pool EC2 holds nothing for", unheld),
        ("a pool with no provisioned CIDR", pool.as_str()),
    ];
    for (case, named) in rows {
        let (status, body) = elbv2(
            &router,
            ACCOUNT_KEY,
            "ModifyIpPools",
            &[
                ("LoadBalancerArn", load_balancer.as_str()),
                ("IpamPools.Ipv4IpamPoolId", named),
            ],
        )
        .await;
        let code = error_code(&body);
        assert_eq!(
            (status, code.as_str()),
            (400, VALIDATION_ERROR),
            "case {case:?}: expected 400 {VALIDATION_ERROR}, got {status} with body {body}"
        );
        let reported = reported_pool(&router, &load_balancer).await;
        assert_eq!(
            reported, None,
            "case {case:?}: a refused write must record no pool, got {reported:?}"
        );
    }

    // And the same pool, once EC2 reports a range provisioned to it, is recorded — read back
    // where a client reads it.
    provision(&router, &pool).await;
    let served = as_account(
        &router,
        "ModifyIpPools",
        &[
            ("LoadBalancerArn", load_balancer.as_str()),
            ("IpamPools.Ipv4IpamPoolId", pool.as_str()),
        ],
    )
    .await;
    assert_eq!(
        opt_element(&served, "Ipv4IpamPoolId"),
        Some(pool.clone()),
        "case a pool with a provisioned CIDR: expected the write to answer the pool, got \
         {served}"
    );
    let reported = reported_pool(&router, &load_balancer).await;
    assert_eq!(
        reported,
        Some(pool.clone()),
        "case a pool with a provisioned CIDR: the load balancer must report it, got \
         {reported:?}"
    );
}

#[tokio::test]
async fn a_create_takes_an_ip_pool_on_the_same_terms_as_the_modification() {
    let router = router();
    let pool = given_pool(&router).await;
    let vpc = element(
        &ec2(&router, "CreateVpc", &[("CidrBlock", "10.92.0.0/16")]).await,
        "vpcId",
    );
    let mut subnets = Vec::new();
    for (block, zone) in [("10.92.1.0/24", "us-east-1a"), ("10.92.2.0/24", "us-east-1b")] {
        let created = ec2(
            &router,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", block),
                ("AvailabilityZone", zone),
            ],
        )
        .await;
        subnets.push(element(&created, "subnetId"));
    }

    // A pool EC2 holds nothing for: refused, and no load balancer of that name is created.
    let (status, body) = create_with_pool(
        &router,
        "ip-pool-create-absent",
        "ipam-pool-00000000000000109",
        &subnets,
    )
    .await;
    let code = error_code(&body);
    assert_eq!(
        (status, code.as_str()),
        (400, VALIDATION_ERROR),
        "case a create naming a pool EC2 holds nothing for: expected 400 {VALIDATION_ERROR}, \
         got {status} with body {body}"
    );

    // The pool it holds, with nothing provisioned to it: refused on the same terms.
    let (status, body) =
        create_with_pool(&router, "ip-pool-create-empty", &pool, &subnets).await;
    let code = error_code(&body);
    assert_eq!(
        (status, code.as_str()),
        (400, VALIDATION_ERROR),
        "case a create naming a pool with no provisioned CIDR: expected 400 \
         {VALIDATION_ERROR}, got {status} with body {body}"
    );

    // And once a range is provisioned to it, the create is served and the load balancer
    // reports the pool it was created with.
    provision(&router, &pool).await;
    let (status, body) =
        create_with_pool(&router, "ip-pool-create-served", &pool, &subnets).await;
    assert_eq!(
        status, 200,
        "case a create naming a pool with a provisioned CIDR: expected 200, got {status} with \
         body {body}"
    );
    let arn = element(&body, "LoadBalancerArn");
    let reported = reported_pool(&router, &arn).await;
    assert_eq!(
        reported,
        Some(pool.clone()),
        "case a create naming a pool with a provisioned CIDR: the load balancer must report \
         it, got {reported:?}"
    );
}
