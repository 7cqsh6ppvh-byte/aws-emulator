// SPDX-License-Identifier: CC0-1.0

//! The IPAM POOL a load balancer draws its addresses from, resolved against the service that
//! owns it: two services, one fact.
//!
//! RULE: a write that records an IPAM pool on a load balancer — `ModifyIpPools` for the pool
//! that replaces the one it carries, `CreateLoadBalancer` for the pool it starts with —
//! records only a pool the account HOLDS, that allocates in the Region the load balancer is
//! in, and that has a CIDR provisioned to it. An IPAM pool is Amazon EC2's resource
//! (`IpamPools$Ipv4IpamPoolId`, "the ID of the IPAM pool") and the addresses a load balancer's
//! network interfaces take come out of the ranges provisioned to it, so a value that service
//! holds no pool for, a pool it reports bound to no Region ("the locale is the Amazon Web
//! Services Region where this IPAM pool is available for allocations", and "[d]efault is none
//! and means any locale"), and a pool it reports no provisioned range for are all refused,
//! each in this service's own words for that precondition, and nothing is recorded on the load
//! balancer. A load balancer ARN this service holds nothing for is the modelled
//! `LoadBalancerNotFound`, which is decided before the pool is looked at.
//!
//! Only the assembled router can pin this: the pool is created, its locale set and its range
//! provisioned, through Amazon EC2's OWN API, which is the seam the load balancing service
//! reads it over.
//!
//! The rows span what the rule generalises over: a pool nothing created, a pool bound to no
//! Region, a pool bound to this Region with nothing provisioned to it, and that same pool once
//! a range has been provisioned — read through both writes that take one.

use std::time::{Duration, Instant};

use service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::state::IPAM_POOL_LOCALE_MESSAGE;
use smithy_server_runtime::MultiServiceRouter;

use crate::elbv2_target_group_write_authorization::{
    as_account, elbv2, error_code, form, router, send, ACCOUNT_KEY, REGION,
};
use crate::query_wire::{element, elements, opt_element, unescape};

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
///
/// `locale` is the Region the pool allocates in (`CreateIpamPoolRequest$Locale`), or `None`
/// for a pool bound to no Region — the difference one row of the table below turns on.
async fn given_pool(router: &MultiServiceRouter, locale: Option<&str>) -> String {
    let ipam = ec2(router, "CreateIpam", &[]).await;
    let scope = element(&ipam, "privateDefaultScopeId");
    let mut params = vec![("IpamScopeId", scope.as_str()), ("AddressFamily", "ipv4")];
    if let Some(locale) = locale {
        params.push(("Locale", locale));
    }
    let created = ec2(router, "CreateIpamPool", &params).await;
    element(&created, "ipamPoolId")
}

/// The sentence a write naming a pool with no range provisioned to it is refused with: the
/// pool the request asked for and what it lacks.
fn no_provisioned_cidr_message(pool: &str) -> String {
    format!("The IPAM pool {pool} does not have a provisioned CIDR")
}

/// The `Message` of an answer, which is the sentence a refused caller reads — with the
/// serializer's XML escaping undone, so an assertion compares the SENTENCE rather than its
/// encoding (the quotes these sentences carry travel as `&apos;`).
fn message(body: &str) -> String {
    unescape(&opt_element(body, "Message").unwrap_or_default())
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
    let regional = given_pool(&router, Some(REGION)).await;
    let unbound = given_pool(&router, None).await;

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
            ("IpamPools.Ipv4IpamPoolId", regional.as_str()),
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

    // (case, the pool the write names, the sentence the refusal states)
    //
    // The rows are the three things EC2 establishes about a pool, each refused in this
    // service's own words for it: it holds no pool under the id at all, it holds one that
    // allocates in no Region in particular, or it holds one that allocates HERE with no range
    // provisioned to it. The last becomes the served case below, once a range is provisioned —
    // which is the only difference between it and a success.
    let unheld = "ipam-pool-00000000000000109";
    let rows: [(&str, &str, String); 3] = [
        // The refusal for a pool EC2 holds none of is EC2's own sentence, which names the id
        // it would not resolve — that is what tells the caller which value it has to fix.
        (
            "a pool EC2 holds nothing for",
            unheld,
            unheld.to_string(),
        ),
        (
            "a pool bound to no Region",
            unbound.as_str(),
            IPAM_POOL_LOCALE_MESSAGE.to_string(),
        ),
        (
            "a pool of this Region with no provisioned CIDR",
            regional.as_str(),
            no_provisioned_cidr_message(&regional),
        ),
    ];
    for (case, named, worded) in rows {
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
        let read = message(&body);
        assert!(
            read.contains(&worded),
            "case {case:?}: expected the refusal to state {worded:?}, got {read:?}"
        );
        let reported = reported_pool(&router, &load_balancer).await;
        assert_eq!(
            reported, None,
            "case {case:?}: a refused write must record no pool, got {reported:?}"
        );
    }

    // And the pool of this Region, once EC2 reports a range provisioned to it, is recorded —
    // read back where a client reads it.
    provision(&router, &regional).await;
    let served = as_account(
        &router,
        "ModifyIpPools",
        &[
            ("LoadBalancerArn", load_balancer.as_str()),
            ("IpamPools.Ipv4IpamPoolId", regional.as_str()),
        ],
    )
    .await;
    assert_eq!(
        opt_element(&served, "Ipv4IpamPoolId"),
        Some(regional.clone()),
        "case a pool with a provisioned CIDR: expected the write to answer the pool, got \
         {served}"
    );
    let reported = reported_pool(&router, &load_balancer).await;
    assert_eq!(
        reported,
        Some(regional.clone()),
        "case a pool with a provisioned CIDR: the load balancer must report it, got \
         {reported:?}"
    );
}

#[tokio::test]
async fn a_create_takes_an_ip_pool_on_the_same_terms_as_the_modification() {
    let router = router();
    let regional = given_pool(&router, Some(REGION)).await;
    let unbound = given_pool(&router, None).await;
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

    // The same three rows as the modification, through the create that takes the pool a load
    // balancer STARTS with: each is refused in the same words, and no load balancer is minted.
    let unheld = "ipam-pool-00000000000000109";
    let rows: [(&str, &str, &str, String); 3] = [
        // As above: the id EC2 would not resolve is what its relayed sentence names.
        (
            "a create naming a pool EC2 holds nothing for",
            "ip-pool-create-absent",
            unheld,
            unheld.to_string(),
        ),
        (
            "a create naming a pool bound to no Region",
            "ip-pool-create-unbound",
            unbound.as_str(),
            IPAM_POOL_LOCALE_MESSAGE.to_string(),
        ),
        (
            "a create naming a pool of this Region with no provisioned CIDR",
            "ip-pool-create-empty",
            regional.as_str(),
            no_provisioned_cidr_message(&regional),
        ),
    ];
    for (case, name, pool, worded) in rows {
        let (status, body) = create_with_pool(&router, name, pool, &subnets).await;
        let code = error_code(&body);
        assert_eq!(
            (status, code.as_str()),
            (400, VALIDATION_ERROR),
            "case {case:?}: expected 400 {VALIDATION_ERROR}, got {status} with body {body}"
        );
        let read = message(&body);
        assert!(
            read.contains(&worded),
            "case {case:?}: expected the refusal to state {worded:?}, got {read:?}"
        );
    }

    // And once a range is provisioned to the pool of this Region, the create is served and
    // the load balancer reports the pool it was created with.
    provision(&router, &regional).await;
    let (status, body) =
        create_with_pool(&router, "ip-pool-create-served", &regional, &subnets).await;
    assert_eq!(
        status, 200,
        "case a create naming a pool with a provisioned CIDR: expected 200, got {status} with \
         body {body}"
    );
    let arn = element(&body, "LoadBalancerArn");
    let reported = reported_pool(&router, &arn).await;
    assert_eq!(
        reported,
        Some(regional.clone()),
        "case a create naming a pool with a provisioned CIDR: the load balancer must report \
         it, got {reported:?}"
    );
}
