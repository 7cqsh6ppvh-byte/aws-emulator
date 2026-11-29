// SPDX-License-Identifier: CC0-1.0

//! An alias record set pointed at an Application Load Balancer under a hosted
//! zone id that is NOT the load balancer's own.
//!
//! The rule under test: **an alias record set's target must lie within the hosted
//! zone its `AliasTarget.HostedZoneId` names, and a target zone AWS publishes the
//! id of holds the resources of ONE service — so an alias declaring what Elastic
//! Load Balancing published for a load balancer under another service's published
//! zone id is refused with HTTP 400 `InvalidChangeBatch`, leaving the zone
//! untouched, while the same alias under the load balancer's own
//! `CanonicalHostedZoneId` is applied.**
//!
//! `AliasTarget$HostedZoneId` is the zone of the TARGET itself — "ELB load
//! balancer: Specify the value of the hosted zone ID for the load balancer …
//! `CanonicalHostedZoneId`", against "CloudFront distribution: Specify
//! `Z2FDTNDATAQYW2`", "Global Accelerator accelerator: Specify
//! `Z2BJ6XQ5FK7U4H`" and "An Amazon S3 bucket configured as a static website:
//! Specify the hosted zone ID for the region that you created the bucket in" — so
//! each published id names one service's resources and a load balancer's address
//! lies within none of them.
//!
//! Three crates have to agree for the rule to hold — EC2 owns the network,
//! Elastic Load Balancing v2 publishes the address its load balancer answers at,
//! Route 53 judges the alias against it — so the suite lives here rather than in
//! any one of them.
//!
//! The rows differ along what the rule generalises over: which published zone the
//! load balancer's own address is wrongly declared under (the two fixed ids and
//! one Region of the Amazon S3 website table). The load balancer's own zone id is
//! the positive control, and every expected value is read from what Elastic Load
//! Balancing published rather than written out here.

use std::sync::Arc;

use bytes::Bytes;
use smithy_server_runtime::MultiServiceRouter;

// The XML element readers and the form encoder this test crate writes ONCE
// (`tests/all/query_wire.rs`).
use crate::query_wire::{element, elements, form_encode, opt_element, xml_escape};

/// The Region every call of this suite is signed for.
const REGION: &str = "us-east-1";

/// The API versions the ec2Query and awsQuery requests carry.
const EC2_API_VERSION: &str = "2016-11-15";
const ELB_VERSION: &str = "2015-12-01";

/// The network the load balancer of this suite runs in. An internal load
/// balancer's nodes carry private addresses only, so the VPC needs no internet
/// gateway.
const VPC_CIDR: &str = "10.90.0.0/16";
const SUBNET_CIDRS: [(&str, &str); 2] = [
    ("10.90.1.0/24", "us-east-1a"),
    ("10.90.2.0/24", "us-east-1b"),
];

/// The zone the alias record sets of this suite are written in.
const ZONE: &str = "foreign-alias-alb.example.com";

/// The ids AWS publishes for the resources of ONE service each, which the rows
/// below declare the load balancer's own address under
/// (`smithy_query(query="doc",shape="AliasTarget",member="HostedZoneId")`, and
/// for the last one the *Amazon S3 Website Endpoints* table it links — the
/// `eu-west-1` entry).
const CLOUDFRONT_ZONE: &str = "Z2FDTNDATAQYW2";
const GLOBAL_ACCELERATOR_ZONE: &str = "Z2BJ6XQ5FK7U4H";
const S3_WEBSITE_ZONE_EU_WEST_1: &str = "Z1BKCTXD74EZPE";

/// The emulator with the three services this suite exercises, mounted on ONE
/// engine exactly as `core/router/src/lib.rs` mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_route53_awsdnsv20130401::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which
/// is what routes the request. The signature is never checked: this router runs
/// with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One member of a form body.
fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// One form-encoded (query-protocol) call of `service`, as its status and its XML
/// body.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(String, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(service))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One EC2 action that must succeed.
async fn ec2(router: &MultiServiceRouter, action: &str, members: &[(String, String)]) -> String {
    let (status, body) = query(router, "ec2", EC2_API_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "setup: EC2 {action} must answer 200, got {status} with body {body}"
    );
    body
}

/// One ELBv2 action that must succeed. The credential scope names THIS model's
/// own routing key, which is how an ELBv2 request is addressed at the model
/// rather than at the Classic one it shares an endpoint with.
async fn elbv2(router: &MultiServiceRouter, action: &str, members: &[(String, String)]) -> String {
    let (status, body) = query(
        router,
        "elasticloadbalancingv2",
        ELB_VERSION,
        action,
        members,
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: ELBv2 {action} must answer 200, got {status} with body {body}"
    );
    body
}

/// One Route 53 call over its restXml wire, as its status and its XML body.
async fn route53(router: &MultiServiceRouter, method: &str, uri: &str, body: &str) -> (u16, String) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("route53.{REGION}.amazonaws.com"))
        .header("content-type", "application/xml")
        .header("authorization", authorization("route53"))
        .body(Bytes::from(body.to_owned()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// The network the load balancer runs in: a VPC, two subnets in different zones
/// and the group the load balancer is placed in.
async fn seed_network(router: &MultiServiceRouter) -> (Vec<String>, String) {
    let vpc = element(
        &ec2(router, "CreateVpc", &[p("CidrBlock", VPC_CIDR)]).await,
        "vpcId",
    );
    let mut subnets = Vec::new();
    for (cidr, zone) in SUBNET_CIDRS {
        subnets.push(element(
            &ec2(
                router,
                "CreateSubnet",
                &[
                    p("VpcId", &vpc),
                    p("CidrBlock", cidr),
                    p("AvailabilityZone", zone),
                ],
            )
            .await,
            "subnetId",
        ));
    }
    let security_group = element(
        &ec2(
            router,
            "CreateSecurityGroup",
            &[
                p("GroupName", "foreign-alias-alb"),
                p("GroupDescription", "the group of the aliased load balancer"),
                p("VpcId", &vpc),
            ],
        )
        .await,
        "groupId",
    );
    (subnets, security_group)
}

/// Create the hosted zone `zone` and answer its bare id.
async fn hosted_zone(router: &MultiServiceRouter, zone: &str, reference: &str) -> String {
    let (status, created) = route53(
        router,
        "POST",
        "/2013-04-01/hostedzone",
        &format!(
            "<CreateHostedZoneRequest \
             xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\"><Name>{zone}</Name>\
             <CallerReference>{reference}</CallerReference></CreateHostedZoneRequest>"
        ),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: expected 201 from CreateHostedZone, got {status} with {created}"
    );
    element(&created, "Id")
        .trim_start_matches("/hostedzone/")
        .to_string()
}

/// `UPSERT` the `A` alias record set that points `name` at `target` in the zone
/// `target_zone_id` names, as its status and its XML body.
async fn upsert_alias(
    router: &MultiServiceRouter,
    zone_id: &str,
    name: &str,
    target: &str,
    target_zone_id: &str,
) -> (u16, String) {
    route53(
        router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
        &format!(
            "<ChangeResourceRecordSetsRequest \
             xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\"><ChangeBatch><Changes>\
             <Change><Action>UPSERT</Action><ResourceRecordSet><Name>{}</Name><Type>A</Type>\
             <AliasTarget><HostedZoneId>{}</HostedZoneId><DNSName>{}</DNSName>\
             <EvaluateTargetHealth>false</EvaluateTargetHealth></AliasTarget>\
             </ResourceRecordSet></Change></Changes></ChangeBatch>\
             </ChangeResourceRecordSetsRequest>",
            xml_escape(name),
            xml_escape(target_zone_id),
            xml_escape(target)
        ),
    )
    .await
}

/// Every record-set name the zone holds right now.
async fn listed_names(router: &MultiServiceRouter, zone_id: &str) -> Vec<String> {
    let (status, listed) = route53(
        router,
        "GET",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
        "",
    )
    .await;
    assert_eq!(
        status, 200,
        "expected 200 from ListResourceRecordSets, got {status} with {listed}"
    );
    elements(&listed, "Name")
}

/// The name a record set written at `label` is reported under: fully qualified
/// and lower-cased.
fn reported_name(label: &str) -> String {
    format!("{label}.{ZONE}.").to_ascii_lowercase()
}

/// One row: the published zone id the load balancer's own address is declared
/// under, and the name the alias stands at.
struct Row {
    case: &'static str,
    label: &'static str,
    zone: &'static str,
}

#[tokio::test]
async fn an_alias_to_a_load_balancer_under_a_foreign_target_zone_is_refused() {
    let rows: &[Row] = &[
        Row {
            case: "the id published for every CloudFront distribution",
            label: "bad-cloudfront",
            zone: CLOUDFRONT_ZONE,
        },
        Row {
            case: "the id published for every Global Accelerator accelerator",
            label: "bad-accelerator",
            zone: GLOBAL_ACCELERATOR_ZONE,
        },
        Row {
            case: "the id published for one Region's Amazon S3 website endpoints",
            label: "bad-s3-website",
            zone: S3_WEBSITE_ZONE_EU_WEST_1,
        },
    ];

    let router = emulator();
    let (subnets, security_group) = seed_network(&router).await;
    let created = elbv2(
        &router,
        "CreateLoadBalancer",
        &[
            p("Name", "foreign-alias-alb"),
            p("Type", "application"),
            p("Scheme", "internal"),
            p("Subnets.member.1", &subnets[0]),
            p("Subnets.member.2", &subnets[1]),
            p("SecurityGroups.member.1", &security_group),
        ],
    )
    .await;
    // What the load balancer PUBLISHED for a client to reach it at, and the zone
    // id an alias to it has to name: both read off Elastic Load Balancing's own
    // answer.
    let published = element(&created, "DNSName");
    let canonical_zone = opt_element(&created, "CanonicalHostedZoneId").unwrap_or_else(|| {
        panic!("setup: the load balancer must report a CanonicalHostedZoneId, got {created}")
    });
    let zone_id = hosted_zone(&router, ZONE, "foreign-alias-alb").await;

    // The positive control: the SAME alias under the load balancer's own zone id
    // is applied, so what the rows below refuse is the zone id, not the target.
    let (status, applied) = upsert_alias(
        &router,
        &zone_id,
        &format!("ok.{ZONE}"),
        &published,
        &canonical_zone,
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the load balancer's own CanonicalHostedZoneId\": expected 200, got {status} with \
         {applied}"
    );
    let names = listed_names(&router, &zone_id).await;
    let ok_name = reported_name("ok");
    assert!(
        names.contains(&ok_name),
        "case \"the load balancer's own CanonicalHostedZoneId\": expected {ok_name} in the \
         listing, got {names:?}"
    );

    for row in rows {
        let case = row.case;
        let (status, refused) = upsert_alias(
            &router,
            &zone_id,
            &format!("{}.{ZONE}", row.label),
            &published,
            row.zone,
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {refused}"
        );
        let code = opt_element(&refused, "Code").unwrap_or_default();
        assert_eq!(
            code, "InvalidChangeBatch",
            "case {case:?}: expected InvalidChangeBatch, got {refused}"
        );
        let expected = format!(
            "[Tried to create an alias that targets {}., type A in zone {}, but the alias target \
             name does not lie within the target zone]",
            published.to_ascii_lowercase(),
            row.zone
        );
        let message = opt_element(&refused, "Message").unwrap_or_default();
        assert_eq!(
            message, expected,
            "case {case:?}: expected the refusal {expected:?}, got {message:?}"
        );
        let names = listed_names(&router, &zone_id).await;
        let stands_at = reported_name(row.label);
        assert!(
            !names.contains(&stands_at),
            "case {case:?}: a refused batch must land nothing, but {stands_at} is listed in \
             {names:?}"
        );
    }
}
