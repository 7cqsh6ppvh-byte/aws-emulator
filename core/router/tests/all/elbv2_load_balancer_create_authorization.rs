// SPDX-License-Identifier: CC0-1.0

//! Authorization of the Elastic Load Balancing v2 call that CREATES a load balancer: three
//! services, one decision.
//!
//! RULE: `CreateLoadBalancer` is served only when the IAM policies in force on the principal
//! the request signed as allow `elasticloadbalancing:CreateLoadBalancer` on the load balancer
//! the call would mint — the ARN built from the request's own `Name` and `Type`, whose id a
//! policy cannot name in advance. The caller is the identity its access key id names (the STS
//! session registry, the same source `sts:GetCallerIdentity` answers from) and its
//! permissions are the documents the account holds for that identity. IAM's order decides: an
//! explicit `Deny` refuses whatever any grant says; otherwise the call needs an `Allow` about
//! it; with neither it falls to IAM's implicit deny. The refusal is HTTP 403 with the error
//! code `AccessDenied` and IAM's own sentence, and NO load balancer is created.
//!
//! The account's own published credential is the account's administrative identity — the IAM
//! store holds no policies for it — so it keeps creating load balancers throughout, which is
//! what every other suite of this emulator signs as.
//!
//! Three services have to agree for that to hold (IAM holds the role and its policies, STS
//! mints the session credential and names its principal, Elastic Load Balancing v2 takes the
//! decision), so this is the suite that can pin it. The request plumbing and the session
//! helper are `elbv2_target_group_write_authorization.rs`'s, reused rather than written
//! twice, and that suite pins the same rule for the calls addressed to a target group that
//! already exists.
//!
//! The rows span what the rule generalises over: what the role's own document says (nothing
//! at all, another service's action, another action of this service, the action on a load
//! balancer of another name, the action on the one being created, a wildcard covering both,
//! an explicit deny over a wildcard allow) and, for a permitted row, the FAMILY the create
//! asks for — since the resource judged carries the type code of the load balancer the call
//! would mint.

use smithy_server_runtime::MultiServiceRouter;

use crate::elbv2_target_group_write_authorization::{
    as_account, elbv2, error_code, form, no_policy_allows, refusal, router, send, session_of,
    ACCOUNT_KEY, ACTION_PREFIX, REGION,
};
use crate::query_wire::{element, elements};

/// The ec2Query API version the network below is created over.
const EC2_VERSION: &str = "2016-11-15";

/// The error code an unauthorized caller is refused with, and the clause IAM closes a
/// refusal with when a readable document denies the action outright.
const ACCESS_DENIED: &str = "AccessDenied";
const EXPLICIT_DENY: &str = "with an explicit deny in an identity-based policy";

/// The network every load balancer below is placed in: one VPC and two subnets in different
/// Availability Zones, which is the smallest placement every family accepts ("you must
/// specify subnets from at least two Availability Zones", `CreateLoadBalancerInput$Subnets`).
const VPC_BLOCK: &str = "10.80.0.0/16";
const SUBNET_BLOCKS: [(&str, &str); 2] = [
    ("10.80.1.0/24", "us-east-1a"),
    ("10.80.2.0/24", "us-east-1b"),
];

/// One ec2Query call made as the account, which must succeed; answers its body.
async fn ec2(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let (status, body) = send(router, ACCOUNT_KEY, "ec2", form(action, EC2_VERSION, params)).await;
    assert_eq!(
        status, 200,
        "setup: EC2 {action} must succeed, got {status} with body {body}"
    );
    body
}

/// The two subnets every create below places its load balancer in, made through Amazon EC2
/// itself.
async fn given_subnets(router: &MultiServiceRouter) -> Vec<String> {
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
    subnets
}

/// One identity-based statement, as a document carrying nothing a form body treats specially.
fn policy(effect: &str, action: &str, resource: &str) -> String {
    format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"{effect}","Action":"{action}","Resource":"{resource}"}}]}}"#
    )
}

/// The resource IAM judges a create of the load balancer `name` of `type_code` against: the
/// ARN the call would mint, whose id — the one field the request does not determine — is the
/// wildcard a policy for a resource that does not exist yet is written with.
fn created_resource(type_code: &str, name: &str) -> String {
    format!(
        "arn:aws:elasticloadbalancing:{REGION}:000000000000:loadbalancer/{type_code}/{name}/*"
    )
}

/// Whether the account holds a load balancer called `name`, read back where a client reads
/// it — as the account, so a refused caller's own grant never decides the answer.
async fn holds(router: &MultiServiceRouter, name: &str) -> bool {
    let (status, body) = elbv2(
        router,
        ACCOUNT_KEY,
        "DescribeLoadBalancers",
        &[("Names.member.1", name)],
    )
    .await;
    status == 200 && elements(&body, "LoadBalancerName").iter().any(|held| held == name)
}

/// One row of the create table.
struct Row {
    case: &'static str,
    role: &'static str,
    /// The inline document in force on the role, or `None` for a role the account grants
    /// nothing.
    document: Option<String>,
    /// The name the row's create asks for, one per row so a row's outcome is read off the
    /// account without another row's create standing in for it.
    name: &'static str,
    /// The `Type` the create names, and the ARN type code it mints under.
    load_balancer_type: Option<&'static str>,
    type_code: &'static str,
    /// `None` where the create is permitted; otherwise the clause the refusal closes with.
    refused_because: Option<String>,
}

#[tokio::test]
async fn a_load_balancer_is_created_only_by_a_principal_the_policies_in_force_allow() {
    let router = router();
    let subnets = given_subnets(&router).await;
    let [first_subnet, second_subnet] = &subnets[..] else {
        panic!("setup: expected the two subnets EC2 created, got {subnets:?}")
    };
    let action = format!("{ACTION_PREFIX}:CreateLoadBalancer");

    let rows = [
        Row {
            case: "a role the account grants nothing",
            role: "elb-create-no-document",
            document: None,
            name: "authz-create-none",
            load_balancer_type: None,
            type_code: "app",
            refused_because: Some(no_policy_allows(&action)),
        },
        Row {
            case: "another service's action",
            role: "elb-create-ecs-only",
            document: Some(policy("Allow", "ecs:CreateService", "*")),
            name: "authz-create-ecs",
            load_balancer_type: None,
            type_code: "app",
            refused_because: Some(no_policy_allows(&action)),
        },
        Row {
            case: "another action of this service",
            role: "elb-create-describe-only",
            document: Some(policy(
                "Allow",
                "elasticloadbalancing:DescribeLoadBalancers",
                "*",
            )),
            name: "authz-create-describe",
            load_balancer_type: None,
            type_code: "app",
            refused_because: Some(no_policy_allows(&action)),
        },
        Row {
            case: "the action on a load balancer of another name",
            role: "elb-create-other-name",
            document: Some(policy(
                "Allow",
                "elasticloadbalancing:CreateLoadBalancer",
                &created_resource("app", "authz-create-elsewhere"),
            )),
            name: "authz-create-scoped",
            load_balancer_type: None,
            type_code: "app",
            refused_because: Some(no_policy_allows(&action)),
        },
        Row {
            case: "the action on the load balancer being created",
            role: "elb-create-exact-grant",
            document: Some(policy(
                "Allow",
                "elasticloadbalancing:CreateLoadBalancer",
                &created_resource("app", "authz-create-granted"),
            )),
            name: "authz-create-granted",
            load_balancer_type: None,
            type_code: "app",
            refused_because: None,
        },
        Row {
            case: "a wildcard covering the action and the resource",
            role: "elb-create-wildcard",
            document: Some(policy("Allow", "elasticloadbalancing:*", "*")),
            name: "authz-create-wildcard",
            load_balancer_type: None,
            type_code: "app",
            refused_because: None,
        },
        Row {
            case: "a wildcard, for a network load balancer",
            role: "elb-create-network",
            document: Some(policy("Allow", "elasticloadbalancing:*", "*")),
            name: "authz-create-network",
            load_balancer_type: Some("network"),
            type_code: "net",
            refused_because: None,
        },
        Row {
            case: "an explicit deny over a wildcard allow",
            role: "elb-create-explicit-deny",
            document: Some(
                concat!(
                    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","#,
                    r#""Action":"elasticloadbalancing:*","Resource":"*"},"#,
                    r#"{"Effect":"Deny","Action":"elasticloadbalancing:CreateLoadBalancer","#,
                    r#""Resource":"*"}]}"#
                )
                .to_string(),
            ),
            name: "authz-create-denied",
            load_balancer_type: None,
            type_code: "app",
            refused_because: Some(EXPLICIT_DENY.to_string()),
        },
    ];

    for row in rows {
        let Row {
            case,
            role,
            document,
            name,
            load_balancer_type,
            type_code,
            refused_because,
        } = row;
        let session = session_of(&router, role, document.as_deref()).await;
        let mut params: Vec<(&str, &str)> = vec![
            ("Name", name),
            ("Scheme", "internal"),
            ("Subnets.member.1", first_subnet.as_str()),
            ("Subnets.member.2", second_subnet.as_str()),
        ];
        if let Some(family) = load_balancer_type {
            params.push(("Type", family));
        }
        let (status, body) = elbv2(&router, &session.key, "CreateLoadBalancer", &params).await;
        match &refused_because {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the create to be served, got {status} with body \
                     {body}"
                );
                assert!(
                    holds(&router, name).await,
                    "case {case:?}: a served create must leave the load balancer in the account"
                );
            }
            Some(reason) => {
                assert_eq!(
                    status, 403,
                    "case {case:?}: expected HTTP 403, got {status} with body {body}"
                );
                let code = error_code(&body);
                assert_eq!(
                    code, ACCESS_DENIED,
                    "case {case:?}: expected the error code {ACCESS_DENIED}, got {code:?} in \
                     {body}"
                );
                let stated = element(&body, "Message");
                let expected = refusal(
                    &session.principal,
                    &action,
                    &created_resource(type_code, name),
                    reason,
                );
                assert_eq!(
                    stated, expected,
                    "case {case:?}: expected IAM's sentence {expected:?}, got {stated:?}"
                );
                assert!(
                    !holds(&router, name).await,
                    "case {case:?}: a refused create must create nothing"
                );
            }
        }
    }

    // And the account itself keeps creating, which is what every other suite signs as.
    let served = as_account(
        &router,
        "CreateLoadBalancer",
        &[
            ("Name", "authz-create-account"),
            ("Scheme", "internal"),
            ("Subnets.member.1", first_subnet.as_str()),
            ("Subnets.member.2", second_subnet.as_str()),
        ],
    )
    .await;
    assert!(
        served.contains("<LoadBalancerArn>"),
        "case the account's own credential: expected the create to be served, got {served}"
    );
}
