// SPDX-License-Identifier: CC0-1.0

//! The NAMES a load balancer answers at besides the address it published: the names the
//! account's own DNS resolves to it.
//!
//! RULE under test: **a load balancer answers a request addressed to ANY name the account's own
//! DNS resolves to the address it published — not only to that address itself.** The standard
//! way a client reaches a load balancer under a name of its own is to publish a record for that
//! name in a zone it holds and point the record at the load balancer: an `A` or `AAAA` record
//! set whose `AliasTarget` is "the DNS domain name for another resource with which you want to
//! route traffic to" (`AliasTarget$DNSName`), or a `CNAME` whose value is the load balancer's own
//! `DNSName` — "the public DNS name of the load balancer" (`LoadBalancer$DNSName`). A client
//! that dials the name it published carries THAT name as its `Host`, and the load balancer
//! answers out of its listener's rules and default actions: WHICH name a client used to find the
//! load balancer is no part of what decides the answer ("rules are evaluated in priority order …
//! if the conditions for no rules are met, the actions for the default rule are performed",
//! `CreateRule`).
//!
//! The rows span what the rule generalises over — the FORM of the resolution: an `A` alias, an
//! `AAAA` alias, a `CNAME` naming the published address, and a `CNAME` chain that reaches it in
//! two hops. Beside them stand the names that resolve to the load balancer NOT at all: a name
//! the zone publishes no record for, and a `CNAME` naming another address — neither is served by
//! this load balancer, so the rule cannot be read as "every host is this plane's".
//!
//! Each served name is driven through BOTH of the listener's outcomes — the rule's own action
//! and the listener's default one — so what the name reaches is the listener rather than one
//! fixed answer.
//!
//! This suite mounts Route 53 beside Elastic Load Balancing on ONE engine, because the records
//! are that service's and the resolution is read from its store: the sibling suite
//! `core/router/tests/all/elbv2_https_listener_on_a_started_emulator.rs` drives the same rule on
//! the emulator a customer STARTS, over its HTTPS listener.

use std::sync::Arc;

use smithy_server_runtime::MultiServiceRouter;

use crate::alb_data_plane::{add_rule, fixed_response, path_pattern, send};
use crate::provisioning_loop::{action, call, p};

/// The apex of the zone the account publishes these names in.
const APEX: &str = "resolved-name-probe.test";

/// The XML namespace every Route 53 request document of this API version carries.
const ROUTE53_XMLNS: &str = "https://route53.amazonaws.com/doc/2013-04-01/";

/// What the listener's DEFAULT action answers, and what its priority-10 rule answers for the one
/// path it carries a condition on.
const DEFAULT_STATUS: u16 = 403;
const DEFAULT_BODY: &str = "the listener's own refusal";
const RULE_STATUS: u16 = 200;
const RULE_BODY: &str = "the rule's own answer";
const RULE_PATH: &str = "/admitted";

/// A router carrying Elastic Load Balancing and Route 53 over ONE shared engine: the records a
/// name resolves through are Route 53's, and the load balancer they name is this service's.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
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

/// One Route 53 call over its restXml wire, answered with its status and body.
async fn route53(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    document: &str,
) -> (u16, String) {
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://route53.amazonaws.com{uri}"))
        .header("host", "route53.amazonaws.com")
        .header("content-type", "application/xml")
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/route53/aws4_request, \
             SignedHeaders=host, Signature=0000",
        )
        .body(bytes::Bytes::from(document.to_owned()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = String::from_utf8_lossy(response.body()).to_string();
    (status, body)
}

/// Create the public hosted zone for [`APEX`] and answer the bare (`Z…`) id it was minted with.
async fn create_zone(router: &MultiServiceRouter) -> String {
    let (status, body) = route53(
        router,
        "POST",
        "/2013-04-01/hostedzone",
        &format!(
            "<CreateHostedZoneRequest xmlns=\"{ROUTE53_XMLNS}\"><Name>{APEX}</Name>\
             <CallerReference>resolved-name-probe</CallerReference></CreateHostedZoneRequest>"
        ),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: creating the zone for {APEX} must answer 201, got {status} with {body}"
    );
    let id = crate::provisioning_loop::first_text(&body, "Id")
        .unwrap_or_else(|| panic!("setup: the created zone must carry an Id, got {body}"));
    id.rsplit('/').next().unwrap_or_default().to_string()
}

/// Publish one record set in `zone`, which must be accepted.
async fn publish(router: &MultiServiceRouter, case: &str, zone: &str, record_set: &str) {
    let (status, body) = route53(
        router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone}/rrset"),
        &format!(
            "<ChangeResourceRecordSetsRequest xmlns=\"{ROUTE53_XMLNS}\"><ChangeBatch><Changes>\
             <Change><Action>CREATE</Action>{record_set}</Change></Changes></ChangeBatch>\
             </ChangeResourceRecordSetsRequest>"
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup {case}: publishing the record must answer 200, got {status} with {body}"
    );
}

/// An `A` or `AAAA` record set at `name` whose `AliasTarget` names `target` in `zone_id` — the
/// alias a client publishes to point a name of its own at a load balancer.
fn alias_record(name: &str, rr_type: &str, zone_id: &str, target: &str) -> String {
    format!(
        "<ResourceRecordSet><Name>{name}</Name><Type>{rr_type}</Type><AliasTarget>\
         <HostedZoneId>{zone_id}</HostedZoneId><DNSName>{target}</DNSName>\
         <EvaluateTargetHealth>false</EvaluateTargetHealth></AliasTarget></ResourceRecordSet>"
    )
}

/// A `CNAME` record set at `name` whose value is `value`.
fn cname_record(name: &str, value: &str) -> String {
    format!(
        "<ResourceRecordSet><Name>{name}</Name><Type>CNAME</Type><TTL>60</TTL>\
         <ResourceRecords><ResourceRecord><Value>{value}</Value></ResourceRecord>\
         </ResourceRecords></ResourceRecordSet>"
    )
}

/// Create one Application Load Balancer and answer `(its ARN, the address it published, the
/// hosted zone a record of it names)`.
async fn load_balancer(router: &MultiServiceRouter, name: &str) -> (String, String, String) {
    let mut form = action("CreateLoadBalancer");
    form.push(p("Name", name));
    form.push(p("Subnets.member.1", "subnet-11111111"));
    form.push(p("Subnets.member.2", "subnet-22222222"));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "setup: CreateLoadBalancer must answer 200, got {} with {}",
        reply.status, reply.body
    );
    let read = |tag: &str| {
        reply
            .text(tag)
            .unwrap_or_else(|| panic!("setup: the create must report {tag}, got {}", reply.body))
    };
    (
        read("LoadBalancerArn"),
        read("DNSName"),
        read("CanonicalHostedZoneId"),
    )
}

/// Look at `DescribeLoadBalancers` until the load balancer reports the state the clock owes it,
/// which is what a client waits for before sending traffic: a load balancer still coming up is
/// publishing a name its listeners do not serve on yet.
async fn wait_until_active(router: &MultiServiceRouter, lb_arn: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let mut form = action("DescribeLoadBalancers");
        form.push(p("LoadBalancerArns.member.1", lb_arn));
        let reply = call(router, &form).await;
        if reply.body.contains("<Code>active</Code>") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "setup: the load balancer never reported itself active, last answer {}",
            reply.body
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// Create the `HTTP:80` listener whose default action is the refusal above, and answer its ARN.
async fn create_listener(router: &MultiServiceRouter, lb_arn: &str) -> String {
    let mut form = action("CreateListener");
    form.push(p("LoadBalancerArn", lb_arn));
    form.push(p("Protocol", "HTTP"));
    form.push(p("Port", "80"));
    form.push(p("DefaultActions.member.1.Type", "fixed-response"));
    form.push(p(
        "DefaultActions.member.1.FixedResponseConfig.StatusCode",
        &DEFAULT_STATUS.to_string(),
    ));
    form.push(p(
        "DefaultActions.member.1.FixedResponseConfig.MessageBody",
        DEFAULT_BODY,
    ));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "setup: CreateListener must answer 200, got {} with {}",
        reply.status, reply.body
    );
    reply
        .text("ListenerArn")
        .unwrap_or_else(|| panic!("setup: the create must report a ListenerArn, got {}", reply.body))
}

/// One row: the name a client addresses the load balancer by, the form of the record that
/// resolves it, and whether this load balancer is what it resolves to.
struct Row {
    case: &'static str,
    host: &'static str,
    /// Whether the load balancer's own listener must answer a request carrying that host.
    served: bool,
}

/// The rows the resolution generalises over: each FORM a name is pointed at a load balancer in,
/// and the two kinds of name that resolve to it not at all.
const ROWS: &[Row] = &[
    Row {
        case: "an A alias naming the address the load balancer published",
        host: "alias.resolved-name-probe.test",
        served: true,
    },
    Row {
        case: "an AAAA alias naming the same address",
        host: "quad-a.resolved-name-probe.test",
        served: true,
    },
    Row {
        case: "a CNAME whose value is the address the load balancer published",
        host: "cname.resolved-name-probe.test",
        served: true,
    },
    Row {
        case: "a CNAME chain that reaches that address in two hops",
        host: "front.resolved-name-probe.test",
        served: true,
    },
    Row {
        case: "a name the zone publishes no record for",
        host: "unpublished.resolved-name-probe.test",
        served: false,
    },
    Row {
        case: "a CNAME naming another address altogether",
        host: "elsewhere.resolved-name-probe.test",
        served: false,
    },
];

/// RULE: a load balancer answers a request addressed to any name the account's own DNS resolves
/// to the address it published — through an `A` or `AAAA` alias, through a `CNAME`, or through a
/// chain of them — and the answer is its listener's: the matching rule's action, or the
/// listener's default one. A name that resolves to the load balancer not at all reaches it not
/// at all.
#[tokio::test]
async fn a_load_balancer_answers_at_every_name_its_account_resolves_to_it() {
    let router = emulator();
    let zone = create_zone(&router).await;
    let (lb_arn, published, canonical) = load_balancer(&router, "resolved-name-alb").await;
    let listener_arn = create_listener(&router, &lb_arn).await;
    wait_until_active(&router, &lb_arn).await;
    let mut rule = path_pattern(RULE_PATH);
    rule.extend(fixed_response(&RULE_STATUS.to_string(), RULE_BODY, None));
    add_rule(&router, "the admitted path", &listener_arn, 10, &rule).await;

    // The records the rows are addressed through: each form of pointing a name at the load
    // balancer, and the two that point elsewhere.
    publish(
        &router,
        "the A alias",
        &zone,
        &alias_record(ROWS[0].host, "A", &canonical, &published),
    )
    .await;
    publish(
        &router,
        "the AAAA alias",
        &zone,
        &alias_record(ROWS[1].host, "AAAA", &canonical, &published),
    )
    .await;
    publish(
        &router,
        "the CNAME",
        &zone,
        &cname_record(ROWS[2].host, &published),
    )
    .await;
    publish(
        &router,
        "the first hop of the chain",
        &zone,
        &cname_record(ROWS[3].host, ROWS[2].host),
    )
    .await;
    publish(
        &router,
        "the CNAME naming another address",
        &zone,
        &cname_record(ROWS[5].host, "127.0.0.1:1"),
    )
    .await;

    for row in ROWS {
        // Both of the listener's outcomes, so what the name reaches is the listener itself
        // rather than one fixed answer: the path its rule carries a condition on, and a path
        // no rule mentions.
        for (outcome, target, status, body) in [
            ("the rule's own action", RULE_PATH, RULE_STATUS, RULE_BODY),
            (
                "the listener's default action",
                "/anything-else",
                DEFAULT_STATUS,
                DEFAULT_BODY,
            ),
        ] {
            let case = format!("{}, {outcome}", row.case);
            let answered = send(&router, "GET", row.host, target, &[]).await;
            if row.served {
                assert_eq!(
                    answered.status, status,
                    "case {case:?}: expected HTTP {status} from the listener, got {} with {:?}",
                    answered.status, answered.body
                );
                assert_eq!(
                    answered.body, body,
                    "case {case:?}: expected the configured body {body:?}, got {:?}",
                    answered.body
                );
            } else {
                assert!(
                    answered.body != body && answered.status != status,
                    "case {case:?}: a name that resolves to this load balancer not at all must \
                     not be answered by its listener, got {} with {:?}",
                    answered.status,
                    answered.body
                );
            }
        }
    }
}
