// SPDX-License-Identifier: CC0-1.0

//! A CloudFront distribution over an APPLICATION LOAD BALANCER named as a CUSTOM ORIGIN,
//! driven against the emulator a customer STARTS: the built binary, on its own port, with
//! request authentication on, every control-plane call signed over TLS, and every VIEWER
//! request made by a client holding nothing but the address the distribution published.
//!
//! RULE: **a custom origin is dialled over the protocol its `OriginProtocolPolicy` names —
//! `http-only` "always uses HTTP to connect to the origin", `https-only` always HTTPS, and
//! `match-viewer` "the same protocol that the viewer used to connect to CloudFront" — and the
//! edge serves the origin's own answer only where the origin's endpoint accepts a connection of
//! that kind; an endpoint that accepts none of it is an origin connection CloudFront could not
//! establish, which it answers `504` for, carrying none of the origin's content. Beside it,
//! `Origin$CustomHeaders` is "a list of HTTP header names and values that CloudFront adds to the
//! requests that it sends to the origin", so the load balancer's own `http-header` rule — and
//! not CloudFront's network position — is what admits the edge and refuses a viewer that went
//! round it.**
//!
//! Why this suite is on a STARTED emulator rather than on a router a test assembles. The rule
//! above is about an address a client was HANDED: `Distribution$DomainName` is what a viewer
//! dials, and the load balancer's `DNSName` is what a caller going round the distribution dials.
//! On the emulator a customer runs, both are per-resource listeners of that process — sockets
//! outside the process that opened them, terminating their TLS in band, with credentials
//! verified at the front door and the viewer request carrying none — and the edge's own origin
//! fetch and the load balancer's rule evaluation run as nested calls on the binary's own
//! runtime. A distribution whose published address answers nothing THERE is, to the client
//! holding the name, indistinguishable from one that serves nothing at all, whatever an
//! in-process suite can reach; the sibling
//! [`crate::cloudfront_alb_custom_origin_protocol_policy`] drives the same two rules in process.
//!
//! The rows span what the rules generalise over: each of the three protocol policies, both
//! viewer schemes (which is what `match-viewer` follows), the viewer through the edge against a
//! caller reaching the load balancer directly, and — for that caller — whether the request
//! carries the secret header at all, carries a value the rule does not match, or carries the one
//! it does.
//!
//! The started binary itself is the harness [`Started`] the sibling started-emulator suites
//! share: nothing here starts the binary, signs a call or trusts a certificate a second time.
//!
//! Every clock-owed move is POLLED for until it holds, never slept for, and each deadline is
//! generous: a row asserts that the move HAPPENS, not how fast this host runs.

use std::time::{Duration, Instant};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::query_wire::{element, form_encode};

/// The API versions the two query protocols carry, and CloudFront's own route prefix.
const EC2_VERSION: &str = "2016-11-15";
const ELB_VERSION: &str = "2015-12-01";
const API_VERSION: &str = "2020-05-31";

/// The Region the network and the load balancer are created in — the one
/// [`Started::call`] signs for, so the subnets' zones are that Region's.
const REGION: &str = crate::cfn_deployed_pipeline_on_a_started_emulator::REGION;

/// The name the load balancer and its security group are created under.
const LOAD_BALANCER: &str = "probe-alb-origin";

/// The header the listener's rule matches on, and the value that matches it: the standard way an
/// origin behind a distribution admits the edge and refuses a viewer that bypassed it. Neither
/// is part of any requirement — what the rows pin is that the STATED value decides.
const SECRET_HEADER: &str = "x-origin-secret";
const SECRET_VALUE: &str = "probe-alb-origin-secret";

/// What the listener's RULE answers — the origin's own document — and what its DEFAULT action
/// answers a request carrying no (or a wrong) secret.
const MARKER_BODY: &str = "probe-alb-origin-marker";
const DENIED_BODY: &str = "probe-alb-origin-denied";

/// The statuses those two actions answer with: `FixedResponseActionConfig$StatusCode` takes
/// "the HTTP response code (2XX, 4XX, or 5XX)".
const MARKER_STATUS: u16 = 200;
const DENIED_STATUS: u16 = 403;

/// What CloudFront answers for an origin connection it could not establish, which carries none
/// of the origin's own content.
const GATEWAY_TIMEOUT: u16 = 504;

/// The AWS-managed cache policy `Managed-CachingDisabled`, whose TTLs are all zero: every viewer
/// request under it reaches the origin, so each row reads the answer the edge fetched for THAT
/// request rather than bytes an earlier row left in the cache.
const CACHING_DISABLED: &str = "4135ea2d-6df8-44a3-9df3-4b5a84be39ad";

/// The ids the distribution's origins carry, one per protocol policy, and the path pattern each
/// non-default behaviour routes to its own.
const PLAIN_ORIGIN: &str = "probe-origin-http-only";
const TLS_ORIGIN: &str = "probe-origin-https-only";
const MATCH_ORIGIN: &str = "probe-origin-match-viewer";
const TLS_PATTERN: &str = "/tls/*";
const MATCH_PATTERN: &str = "/mv/*";

/// How long a condition is waited for, and how often it is looked at again. GENEROUS: the wait
/// is on the CONDITION, so this only decides when something that never settles is a failure.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// One form-encoded (query-protocol) call of `signing_name`, which must be served, answered with
/// its XML body.
fn query(
    started: &Started,
    signing_name: &str,
    version: &str,
    action: &str,
    members: &[(String, String)],
) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let (status, answered) = started.call(
        signing_name,
        "POST",
        "/",
        &[("content-type", "application/x-www-form-urlencoded")],
        body.into_bytes(),
    );
    assert_eq!(
        status, 200,
        "setup: {signing_name} {action} must answer 200, got {status} with {answered}; the \
         log:\n{}",
        started.log()
    );
    answered
}

/// One Amazon EC2 call that must be served.
fn ec2(started: &Started, action: &str, members: &[(String, String)]) -> String {
    query(started, "ec2", EC2_VERSION, action, members)
}

/// One Elastic Load Balancing v2 call that must be served.
fn elbv2(started: &Started, action: &str, members: &[(String, String)]) -> String {
    query(started, "elasticloadbalancing", ELB_VERSION, action, members)
}

/// One CloudFront control-plane call, answered with its status and its body.
fn cloudfront(started: &Started, method: &str, path: &str, document: &str) -> (u16, String) {
    let headers: Vec<(&str, &str)> = match document.is_empty() {
        true => Vec::new(),
        false => vec![("content-type", "application/xml")],
    };
    started.call(
        "cloudfront",
        method,
        path,
        &headers,
        document.as_bytes().to_vec(),
    )
}

/// One member of a form body.
fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// One request DIALLED at a published address over `scheme`, carrying no credential at all —
/// which is what a viewer handed a distribution's domain name, and a caller going straight to a
/// load balancer's own address, both send. It goes over the client that trusts the certificate
/// this start published, so both halves of an address that negotiates its encryption in band are
/// reachable.
fn dialled(
    started: &Started,
    case: &str,
    scheme: &str,
    authority: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> (u16, String) {
    let url = format!("{scheme}://{authority}{path}");
    let mut request = started.client().get(&url);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let answered = request.send().unwrap_or_else(|error| {
        panic!(
            "case {case:?}: the published address {url} answered nothing: {error}; the log:\n{}",
            started.log()
        )
    });
    let status = answered.status().as_u16();
    (status, answered.text().unwrap_or_default())
}

/// The network an internet-facing load balancer is placed in, built through Amazon EC2 itself so
/// every id the placement carries is one EC2 handed out: a VPC with an internet gateway attached
/// (which is what a public placement needs), two subnets in two zones, and a security group
/// admitting `tcp/80` from the CloudFront origin-facing managed prefix list — the standard way
/// an origin behind a distribution is reached by the edge and by nothing else.
///
/// Answers `(subnet ids, security group id)`.
fn public_network(started: &Started) -> (Vec<String>, String) {
    let vpc = element(
        &ec2(started, "CreateVpc", &[p("CidrBlock", "10.77.0.0/16")]),
        "vpcId",
    );
    let gateway = element(
        &ec2(started, "CreateInternetGateway", &[]),
        "internetGatewayId",
    );
    ec2(
        started,
        "AttachInternetGateway",
        &[p("InternetGatewayId", &gateway), p("VpcId", &vpc)],
    );
    let mut subnets = Vec::new();
    for (index, zone) in [format!("{REGION}a"), format!("{REGION}b")]
        .iter()
        .enumerate()
    {
        let created = ec2(
            started,
            "CreateSubnet",
            &[
                p("VpcId", &vpc),
                p("CidrBlock", &format!("10.77.{}.0/24", index + 1)),
                p("AvailabilityZone", zone),
            ],
        );
        subnets.push(element(&created, "subnetId"));
    }
    let security_group = element(
        &ec2(
            started,
            "CreateSecurityGroup",
            &[
                p("GroupName", LOAD_BALANCER),
                p("GroupDescription", "admits the CloudFront origin-facing list"),
                p("VpcId", &vpc),
            ],
        ),
        "groupId",
    );
    // The AWS-managed prefix list of the addresses CloudFront reaches an origin from, which is
    // the only source this group admits: EC2 publishes it, so the id is one EC2 reported.
    let listed = ec2(
        started,
        "DescribeManagedPrefixLists",
        &[
            p("Filter.1.Name", "prefix-list-name"),
            p(
                "Filter.1.Value.1",
                "com.amazonaws.global.cloudfront.origin-facing",
            ),
        ],
    );
    let prefix_list = element(&listed, "prefixListId");
    assert!(
        !prefix_list.is_empty(),
        "setup: EC2 must publish the CloudFront origin-facing prefix list, got {listed}"
    );
    ec2(
        started,
        "AuthorizeSecurityGroupIngress",
        &[
            p("GroupId", &security_group),
            p("IpPermissions.1.IpProtocol", "tcp"),
            p("IpPermissions.1.FromPort", "80"),
            p("IpPermissions.1.ToPort", "80"),
            p("IpPermissions.1.PrefixListIds.1.PrefixListId", &prefix_list),
        ],
    );
    (subnets, security_group)
}

/// One internet-facing Application Load Balancer whose single `HTTP:80` listener answers the
/// denial by default and the marker for a request carrying the secret header, placed in
/// `placement`. Answers the `DNSName` it publishes, once the clock owes it `active`.
fn load_balancer(started: &Started, placement: &(Vec<String>, String)) -> String {
    let (subnets, security_group) = placement;
    let mut create = vec![
        p("Name", LOAD_BALANCER),
        p("Type", "application"),
        p("Scheme", "internet-facing"),
        p("IpAddressType", "ipv4"),
        p("SecurityGroups.member.1", security_group),
    ];
    for (index, subnet) in subnets.iter().enumerate() {
        create.push(p(&format!("Subnets.member.{}", index + 1), subnet));
    }
    let created = elbv2(started, "CreateLoadBalancer", &create);
    let arn = element(&created, "LoadBalancerArn");
    let published = element(&created, "DNSName");
    let listener = elbv2(
        started,
        "CreateListener",
        &[
            p("LoadBalancerArn", &arn),
            p("Protocol", "HTTP"),
            p("Port", "80"),
            p("DefaultActions.member.1.Type", "fixed-response"),
            p(
                "DefaultActions.member.1.FixedResponseConfig.StatusCode",
                &DENIED_STATUS.to_string(),
            ),
            p(
                "DefaultActions.member.1.FixedResponseConfig.MessageBody",
                DENIED_BODY,
            ),
            p(
                "DefaultActions.member.1.FixedResponseConfig.ContentType",
                "text/plain",
            ),
        ],
    );
    let listener_arn = element(&listener, "ListenerArn");
    elbv2(
        started,
        "CreateRule",
        &[
            p("ListenerArn", &listener_arn),
            p("Priority", "1"),
            p("Conditions.member.1.Field", "http-header"),
            p(
                "Conditions.member.1.HttpHeaderConfig.HttpHeaderName",
                SECRET_HEADER,
            ),
            p(
                "Conditions.member.1.HttpHeaderConfig.Values.member.1",
                SECRET_VALUE,
            ),
            p("Actions.member.1.Type", "fixed-response"),
            p(
                "Actions.member.1.FixedResponseConfig.StatusCode",
                &MARKER_STATUS.to_string(),
            ),
            p(
                "Actions.member.1.FixedResponseConfig.MessageBody",
                MARKER_BODY,
            ),
            p(
                "Actions.member.1.FixedResponseConfig.ContentType",
                "text/plain",
            ),
        ],
    );
    // Look at `DescribeLoadBalancers` until the load balancer reports the state the clock owes
    // it, which is what a client waits for before sending traffic.
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let described = loop {
        let described = elbv2(
            started,
            "DescribeLoadBalancers",
            &[p("LoadBalancerArns.member.1", &arn)],
        );
        if described.contains("<Code>active</Code>") {
            break described;
        }
        assert!(
            Instant::now() < deadline,
            "the load balancer never reported itself active inside {SETTLE_DEADLINE:?}, last \
             answer {described}"
        );
        std::thread::sleep(LOOK_INTERVAL);
    };
    // What a client waiting on that load balancer reads off it: the placement it asked for, the
    // address it is reachable at, and the zone a DNS record of that address names.
    let required: &[(&str, String)] = &[
        ("its own type", "<Type>application</Type>".to_string()),
        (
            "the scheme it was created under",
            "<Scheme>internet-facing</Scheme>".to_string(),
        ),
        (
            "the address family it serves",
            "<IpAddressType>ipv4</IpAddressType>".to_string(),
        ),
        (
            "the first subnet it is placed in",
            format!("<SubnetId>{}</SubnetId>", subnets[0]),
        ),
        (
            "the second subnet it is placed in",
            format!("<SubnetId>{}</SubnetId>", subnets[1]),
        ),
        (
            "the security group that admits the edge",
            format!("<member>{security_group}</member>"),
        ),
        (
            "the name it was created under",
            format!("<LoadBalancerName>{LOAD_BALANCER}</LoadBalancerName>"),
        ),
        (
            "the address it publishes",
            format!("<DNSName>{published}</DNSName>"),
        ),
        (
            "the hosted zone a DNS record of it names",
            "<CanonicalHostedZoneId>".to_string(),
        ),
    ];
    for (case, fragment) in required {
        assert!(
            described.contains(fragment.as_str()),
            "case {case:?}: DescribeLoadBalancers must report {fragment:?}, got {described}"
        );
    }
    // The same record read the other way a client reads one: by the NAME it created the load
    // balancer under rather than by the ARN the create answered.
    let by_name = elbv2(
        started,
        "DescribeLoadBalancers",
        &[p("Names.member.1", LOAD_BALANCER)],
    );
    assert!(
        by_name.contains(&format!("<DNSName>{published}</DNSName>"))
            && by_name.contains("<Code>active</Code>"),
        "DescribeLoadBalancers by name must report the same active load balancer, got {by_name}"
    );
    // The listener and the rule the edge's own origin request will be decided by, read back.
    let listeners = elbv2(started, "DescribeListeners", &[p("LoadBalancerArn", &arn)]);
    assert!(
        listeners.contains("<Protocol>HTTP</Protocol>") && listeners.contains("<Port>80</Port>"),
        "DescribeListeners must report the listener that was created, got {listeners}"
    );
    let rules = elbv2(started, "DescribeRules", &[p("ListenerArn", &listener_arn)]);
    assert!(
        rules.contains(SECRET_HEADER) && rules.contains(MARKER_BODY),
        "DescribeRules must report the header rule that was created, got {rules}"
    );
    published
}

/// `CreateDistribution` over the load balancer `published` with one CUSTOM origin per protocol
/// policy — each on the standard ports, with the connection bounds the recorded configuration
/// carries, and each adding the secret header to the requests the edge sends it. Answers
/// `(Id, DomainName)`, once the clock owes the distribution `Deployed`.
fn deployed_distribution(started: &Started, published: &str) -> (String, String) {
    let custom_headers = format!(
        "<CustomHeaders><Quantity>1</Quantity><Items><OriginCustomHeader>\
         <HeaderName>{SECRET_HEADER}</HeaderName><HeaderValue>{SECRET_VALUE}</HeaderValue>\
         </OriginCustomHeader></Items></CustomHeaders>"
    );
    let origins: String = [
        (PLAIN_ORIGIN, "http-only"),
        (TLS_ORIGIN, "https-only"),
        (MATCH_ORIGIN, "match-viewer"),
    ]
    .iter()
    .map(|(id, policy)| {
        format!(
            "<Origin><Id>{id}</Id><DomainName>{published}</DomainName>{custom_headers}\
             <CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
             <OriginProtocolPolicy>{policy}</OriginProtocolPolicy></CustomOriginConfig>\
             <ConnectionAttempts>1</ConnectionAttempts><ConnectionTimeout>2</ConnectionTimeout>\
             </Origin>"
        )
    })
    .collect();
    let behaviors: String = [(TLS_PATTERN, TLS_ORIGIN), (MATCH_PATTERN, MATCH_ORIGIN)]
        .iter()
        .map(|(pattern, id)| {
            format!(
                "<CacheBehavior><PathPattern>{pattern}</PathPattern>\
                 <TargetOriginId>{id}</TargetOriginId>\
                 <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
                 <CachePolicyId>{CACHING_DISABLED}</CachePolicyId></CacheBehavior>"
            )
        })
        .collect();
    let config = format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>probe-alb-custom-origin</CallerReference>\
         <Origins><Quantity>3</Quantity><Items>{origins}</Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>{PLAIN_ORIGIN}</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <CachePolicyId>{CACHING_DISABLED}</CachePolicyId></DefaultCacheBehavior>\
         <CacheBehaviors><Quantity>2</Quantity><Items>{behaviors}</Items></CacheBehaviors>\
         <CustomErrorResponses><Quantity>1</Quantity><Items><CustomErrorResponse>\
         <ErrorCode>504</ErrorCode><ErrorCachingMinTTL>0</ErrorCachingMinTTL>\
         </CustomErrorResponse></Items></CustomErrorResponses>\
         <Comment>an application load balancer behind a custom origin</Comment>\
         <Enabled>true</Enabled></DistributionConfig>"
    );
    let (status, body) = cloudfront(started, "POST", &format!("/{API_VERSION}/distribution"), &config);
    assert_eq!(
        status, 201,
        "CreateDistribution must succeed, got {status} with {body}; the log:\n{}",
        started.log()
    );
    let (id, domain) = (element(&body, "Id"), element(&body, "DomainName"));
    assert!(
        !id.is_empty() && !domain.is_empty(),
        "the created distribution reports no Id or DomainName: {body}"
    );
    // The address the viewer rows dial: the value a client is HANDED, which has to be one this
    // process answers on — a host carrying the port it answers on, dialled as given
    // ([`crate::cloudfront_oac_s3_origin_edge::is_published_edge_address`] is the whole rule).
    assert!(
        crate::cloudfront_oac_s3_origin_edge::is_published_edge_address(&domain),
        "the published DomainName must be an address this emulator answers on, got {domain:?}; \
         the log:\n{}",
        started.log()
    );
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, read) =
            cloudfront(started, "GET", &format!("/{API_VERSION}/distribution/{id}"), "");
        assert_eq!(
            status, 200,
            "GetDistribution must be served, got {status} with {read}"
        );
        if element(&read, "Status") == "Deployed" {
            // What a client reads off the distribution it waited for: the address it publishes
            // and the configuration the edge rows below are decided by.
            for (case, fragment) in [
                (
                    "the address it publishes",
                    format!("<DomainName>{domain}</DomainName>"),
                ),
                (
                    "the origin its default behaviour targets",
                    format!("<Id>{PLAIN_ORIGIN}</Id>"),
                ),
                (
                    "the header it adds to every origin request",
                    SECRET_HEADER.to_string(),
                ),
                (
                    "the path pattern of its encrypted-origin behaviour",
                    format!("<PathPattern>{TLS_PATTERN}</PathPattern>"),
                ),
            ] {
                assert!(
                    read.contains(fragment.as_str()),
                    "case {case:?}: GetDistribution must report {fragment:?}, got {read}"
                );
            }
            return (id, domain);
        }
        assert!(
            Instant::now() < deadline,
            "the distribution never reported Deployed inside {SETTLE_DEADLINE:?}, last answer \
             {read}"
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// One row of the edge table: the scheme the VIEWER dialled, the path it asked for, and what it
/// must be served.
struct EdgeRow {
    case: &'static str,
    scheme: &'static str,
    path: &'static str,
    status: u16,
    /// The body the answer must be, or `None` for an answer that must carry none of the
    /// origin's content.
    body: Option<&'static str>,
}

/// The rows the load balancer's only listener decides — one that speaks `HTTP` and terminates no
/// TLS, so a connection in the clear reaches it and an encrypted one reaches nothing.
const EDGE_ROWS: &[EdgeRow] = &[
    EdgeRow {
        case: "an http-only origin, viewer over HTTPS",
        scheme: "https",
        path: "/plain/a",
        status: MARKER_STATUS,
        body: Some(MARKER_BODY),
    },
    EdgeRow {
        case: "the same http-only origin, viewer over HTTP",
        scheme: "http",
        path: "/plain/a",
        status: MARKER_STATUS,
        body: Some(MARKER_BODY),
    },
    EdgeRow {
        case: "an https-only origin whose endpoint accepts no encrypted connection",
        scheme: "https",
        path: "/tls/a",
        status: GATEWAY_TIMEOUT,
        body: None,
    },
    EdgeRow {
        case: "the same https-only origin, viewer over HTTP",
        scheme: "http",
        path: "/tls/a",
        status: GATEWAY_TIMEOUT,
        body: None,
    },
    EdgeRow {
        case: "a match-viewer origin, viewer over HTTP",
        scheme: "http",
        path: "/mv/a",
        status: MARKER_STATUS,
        body: Some(MARKER_BODY),
    },
    EdgeRow {
        case: "the same match-viewer origin, viewer over HTTPS",
        scheme: "https",
        path: "/mv/a",
        status: GATEWAY_TIMEOUT,
        body: None,
    },
];

/// One row of the direct-caller table: what the request states for the secret header, and what
/// the load balancer's own listener answers it.
struct DirectRow {
    case: &'static str,
    /// The value the caller states for the secret header, if any.
    stated: Option<&'static str>,
    status: u16,
    body: &'static str,
}

/// The rows a caller that goes ROUND the distribution is decided by: the same listener, the same
/// rule, and the header the edge adds is the only difference between them.
const DIRECT_ROWS: &[DirectRow] = &[
    DirectRow {
        case: "a direct caller carrying no secret header",
        stated: None,
        status: DENIED_STATUS,
        body: DENIED_BODY,
    },
    DirectRow {
        case: "a direct caller carrying a value the rule does not match",
        stated: Some("not-the-secret"),
        status: DENIED_STATUS,
        body: DENIED_BODY,
    },
    DirectRow {
        case: "a direct caller carrying the value the rule matches",
        stated: Some(SECRET_VALUE),
        status: MARKER_STATUS,
        body: MARKER_BODY,
    },
];

/// RULE: on the emulator a customer starts, the address a distribution publishes answers a
/// viewer; the protocol policy decides which kind of connection its custom origin is dialled
/// over, and an endpoint accepting none of that kind is the `504` CloudFront answers for an
/// origin connection it could not establish; and the origin's custom headers are what the load
/// balancer's own listener rule admits — a caller that goes round the distribution carrying none
/// of them is refused by that rule.
#[test]
fn a_started_emulator_serves_an_alb_custom_origin_at_the_address_it_published() {
    let started = Started::start();
    let placement = public_network(&started);
    let published = load_balancer(&started, &placement);
    // The load balancer's own published address is dialled by the direct rows below, so it has
    // to be an address this process answers on: the name its own service publishes, carrying
    // the port of the socket this emulator serves it at
    // (`elbv2_published_address_enforces_its_web_acl::dialable_port`, which asserts both).
    let _port = crate::elbv2_published_address_enforces_its_web_acl::dialable_port(
        "the address the load balancer published",
        &published,
    );
    let (_id, domain) = deployed_distribution(&started, &published);

    for row in EDGE_ROWS {
        let case = row.case;
        let (status, body) = dialled(&started, case, row.scheme, &domain, row.path, &[]);
        assert_eq!(
            status, row.status,
            "case {case:?}: expected HTTP {} through the edge, got {status} with body {body:?}",
            row.status
        );
        match row.body {
            Some(expected) => assert_eq!(
                body, expected,
                "case {case:?}: expected the load balancer's own body {expected:?} through the \
                 edge, got {body:?}"
            ),
            None => assert!(
                !body.contains(MARKER_BODY) && !body.contains(DENIED_BODY),
                "case {case:?}: an answer for an origin connection that was never established \
                 must carry none of the origin's content, got {body:?}"
            ),
        }
    }

    // The same viewer request made at the emulator's OWN endpoint, stating the address the
    // distribution published as the host it addressed: one data plane, reached from either
    // address, which is what a client holding only this emulator's endpoint can do.
    let case = "a viewer at this emulator's own endpoint, addressed to the published name";
    let (status, body) = dialled(
        &started,
        case,
        "https",
        &started.authority(),
        "/plain/a",
        &[("host", domain.as_str())],
    );
    assert_eq!(
        status, MARKER_STATUS,
        "case {case:?}: expected HTTP {MARKER_STATUS}, got {status} with body {body:?}"
    );
    assert_eq!(
        body, MARKER_BODY,
        "case {case:?}: expected the load balancer's own body {MARKER_BODY:?}, got {body:?}"
    );

    for row in DIRECT_ROWS {
        let case = row.case;
        let headers: Vec<(&str, &str)> = row
            .stated
            .map(|value| vec![(SECRET_HEADER, value)])
            .unwrap_or_default();
        let (status, body) = dialled(&started, case, "http", &published, "/plain/a", &headers);
        assert_eq!(
            status, row.status,
            "case {case:?}: expected the listener's HTTP {}, got {status} with body {body:?}",
            row.status
        );
        assert_eq!(
            body, row.body,
            "case {case:?}: expected the listener's own body {:?}, got {body:?}",
            row.body
        );
    }
}
