// SPDX-License-Identifier: CC0-1.0

//! EVERY reader of a VPC-origin distribution publishes the ONE address a viewer can dial, and a
//! viewer handed the value any of them reported is served that distribution's own answer from
//! the internal Application Load Balancer behind its VPC origin.
//!
//! RULE: **an address this service publishes for a client to DIAL — `Distribution$DomainName`,
//! "the domain name that CloudFront assigns when you create a distribution" — is the authority
//! of the socket this emulator serves that distribution's edge on: a host carrying the port it
//! answers on, with no scheme and no URI path in it, so a client can both write it in a `Host`
//! header and dial it as given; it names ONE distribution, so the value every reader of that
//! distribution reports is the same one and two distributions never share it; and a viewer that
//! composes `https://<DomainName>/<object>` from it is answered by the edge of THAT
//! distribution, which fetches the object from the origin its own configuration names.** A name
//! in a zone AWS publishes its own endpoints in resolves nowhere near this process, so no reader
//! publishes one.
//!
//! Why this suite lives here: the hop crosses three services on one engine — EC2 holds the
//! network the load balancer is placed in, Elastic Load Balancing opens the address the VPC
//! origin names and evaluates its listener's rules, and CloudFront mints the published address,
//! holds the distributions and performs the origin fetch — so nothing but the assembled emulator
//! can show it.
//!
//! The rows span what the rule generalises over:
//!
//! * WHICH READER the client took the address from — the create's own answer, a read of the
//!   distribution, and the account's listing, which project one record three ways;
//! * WHICH DISTRIBUTION of two over the SAME VPC origin was addressed, each configured with a
//!   different origin header value, so the answer a viewer gets says which distribution's
//!   configuration served it rather than merely that something answered.
//!
//! Siblings: [`crate::cloudfront_vpc_origin_over_an_internal_load_balancer`] drives one
//! distribution's protocol policies and viewer paths, and
//! [`crate::cloudfront_vpc_origin_alb_header_rule_at_the_published_edge`] the direct caller that
//! bypasses the edge. Neither varies the reader the address was taken from, nor holds two
//! distributions over one VPC origin apart. The cloudfront crate's own
//! `published_address_every_mint` suite spans the minting operations and the projections over an
//! origin that is this emulator's own control-plane endpoint; what only the assembled emulator
//! can add — and what this suite is for — is an origin reachable at NO other address than the
//! one Elastic Load Balancing opened for it, where the answer a reader's address serves is what
//! says which distribution's own configuration performed the private fetch.
//!
//! Every clock-owed move is POLLED for until it holds, never slept for, and each deadline is
//! generous: a row asserts that the move HAPPENS, not how fast this host runs.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use smithy_server_runtime::MultiServiceRouter;

// The ONE reading of a published edge address, and the store's own record of the socket opened
// for a distribution (`cloudfront_oac_s3_origin_edge`: `pub(crate)` so every suite that reads a
// published domain name holds it to the one rule).
use crate::cloudfront_oac_s3_origin_edge::{edge_listener_authority, is_published_edge_address};
// The ONE percent-encoder and element readers this test crate keeps for the wire suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{blocks_of, element, form_encode, opt_element};

/// The Region every setup call is signed for.
const REGION: &str = "us-east-1";

/// The API versions the query protocols carry, and CloudFront's own route prefix.
const EC2_VERSION: &str = "2016-11-15";
const ELB_VERSION: &str = "2015-12-01";
const API_VERSION: &str = "2020-05-31";

/// CloudFront's control-plane host.
const CLOUDFRONT_HOST: &str = "cloudfront.amazonaws.com";

/// The load balancer and the VPC origin the two distributions share, and the origin id each of
/// them carries.
const LOAD_BALANCER: &str = "cf-vpc-origin-readers-alb";
const VPC_ORIGIN: &str = "cf-vpc-origin-readers";
const ORIGIN_ID: &str = "alb-vpc-origin";

/// The header the listener's rule matches on, and the value that matches it: the standard way an
/// origin behind a distribution admits the edge and refuses everything else.
const SECRET_HEADER: &str = "x-origin-secret";
const SECRET_VALUE: &str = "vpc-origin-secret-value";

/// What the listener's RULE answers — the origin's own document — and what its DEFAULT action
/// answers a request that does not carry the value the rule requires.
const MARKER_BODY: &str = "vpc-origin-marker-served-by-the-internal-alb";
const DENIED_BODY: &str = "request-without-origin-secret-denied";
const MARKER_STATUS: u16 = 200;
const DENIED_STATUS: u16 = 403;

/// `X-Cache` for an answer the origin produced for this very request, and for one that is itself
/// an error — neither of which the edge served out of its cache.
const MISS: &str = "Miss from cloudfront";
const ERROR: &str = "Error from cloudfront";

/// The object a viewer asks the edge for. The path is the viewer's own and is appended to the
/// origin's address, so the load balancer's listener sees it too.
const VIEWER_PATH: &str = "/sim2real/marker";

/// The AWS-managed cache policy `Managed-CachingDisabled`, whose TTLs are all zero: every viewer
/// request under it reaches the origin, so each row reads what the edge fetched for THAT request
/// rather than bytes an earlier row left in the cache.
const CACHING_DISABLED: &str = "4135ea2d-6df8-44a3-9df3-4b5a84be39ad";

/// The network the load balancer is placed in, created through EC2 itself: an INTERNAL load
/// balancer is the scheme a VPC origin fronts, and such a one needs no internet gateway.
const VPC_CIDR: &str = "10.93.0.0/16";
const SUBNET_CIDRS: [(&str, &str); 2] = [
    ("10.93.1.0/24", "us-east-1a"),
    ("10.93.2.0/24", "us-east-1b"),
];

/// How long a wait for work the CLOCK owes may take before it is a failure, and how long between
/// two looks. Generous on purpose: everything waited for happens in this process, so a loaded
/// host does not decide the outcome.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// What one call answered.
struct Answer {
    status: u16,
    headers: ::http::HeaderMap,
    body: String,
}

impl Answer {
    /// A response header's value, empty when the answer carries none.
    fn header(&self, name: &str) -> String {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    }
}

/// The endpoint this emulator is served at, recorded as the core records it on boot.
const SERVED_AT: &str = "https://127.0.0.1:9297";

/// The emulator as it is ASSEMBLED, on one engine, and SERVED at an endpoint as a started one
/// is: every address a service publishes then takes the form it takes in service. The engine is
/// answered beside the router, because the socket a distribution's edge was given is recorded on
/// it.
fn build_router() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(Arc::clone(&engine));
    // The signature is never checked here, as in every other suite of this crate; the credential
    // scope is what routes a request. A VIEWER request carries no credential at all, as a client
    // of a distribution sends none.
    router.set_request_authentication(false);
    ::emulator_server::EmulatorService::serving_at(&router, SERVED_AT);
    (router, engine)
}

/// A SigV4 `Authorization` whose credential scope names `signing_name`, which is what routes a
/// setup call.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// Dispatch one request as it arrives on the wire, addressed at `uri` with `host`.
async fn dispatch(
    router: &MultiServiceRouter,
    method: &str,
    host: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: Bytes,
) -> Answer {
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", host);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let response = router
        .dispatch(builder.body(body).expect("a well-formed request"))
        .await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body: String::from_utf8_lossy(&body).to_string(),
    }
}

/// One form-encoded (query-protocol) call of `service`, as its status and its XML body.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let host = format!("{service}.{REGION}.amazonaws.com");
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let answered = dispatch(
        router,
        "POST",
        &host,
        &format!("https://{host}/"),
        &[
            ("content-type", "application/x-www-form-urlencoded"),
            ("authorization", &authorization(service)),
        ],
        Bytes::from(body),
    )
    .await;
    (answered.status, answered.body)
}

/// One EC2 call that must be served.
async fn ec2(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    let (status, body) = query(router, "ec2", EC2_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "setup: EC2 {action} must answer 200, got {status} with body {body}"
    );
    body
}

/// One Elastic Load Balancing v2 call that must be served. The credential scope names THIS
/// model's own routing key, which is how an ELBv2 request is addressed at the model rather than
/// at the Classic one it shares an endpoint with.
async fn elbv2(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    let (status, body) = query(router, "elasticloadbalancingv2", ELB_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "setup: ELBv2 {action} must answer 200, got {status} with body {body}"
    );
    body
}

/// One CloudFront control-plane call.
async fn cloudfront(router: &MultiServiceRouter, method: &str, path: &str, body: Bytes) -> Answer {
    dispatch(
        router,
        method,
        CLOUDFRONT_HOST,
        &format!("https://{CLOUDFRONT_HOST}{path}"),
        &[
            ("content-type", "application/xml"),
            ("authorization", &authorization("cloudfront")),
        ],
        body,
    )
    .await
}

/// The subnets of a VPC of this account that the load balancer is placed in.
async fn placement_subnets(router: &MultiServiceRouter) -> Vec<String> {
    let vpc = element(
        &ec2(router, "CreateVpc", &[("CidrBlock", VPC_CIDR)]).await,
        "vpcId",
    );
    let mut subnets = Vec::new();
    for (cidr, zone) in SUBNET_CIDRS {
        let created = ec2(
            router,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", cidr),
                ("AvailabilityZone", zone),
            ],
        )
        .await;
        subnets.push(element(&created, "subnetId"));
    }
    subnets
}

/// Create the INTERNAL load balancer, the HTTP:80 listener whose DEFAULT action refuses every
/// caller, and the priority-1 rule that answers the one carrying the secret header. Answers the
/// load balancer's `(ARN, DNSName)` once the clock has made it active.
async fn load_balancer(router: &MultiServiceRouter) -> (String, String) {
    let subnets = placement_subnets(router).await;
    let created = elbv2(
        router,
        "CreateLoadBalancer",
        &[
            ("Name", LOAD_BALANCER),
            ("Type", "application"),
            ("Scheme", "internal"),
            ("Subnets.member.1", subnets[0].as_str()),
            ("Subnets.member.2", subnets[1].as_str()),
        ],
    )
    .await;
    let arn = element(&created, "LoadBalancerArn");
    let published = element(&created, "DNSName");
    assert!(
        !arn.is_empty() && !published.is_empty(),
        "setup: the created load balancer reports no ARN or DNSName: {created}"
    );

    let listener = elbv2(
        router,
        "CreateListener",
        &[
            ("LoadBalancerArn", arn.as_str()),
            ("Protocol", "HTTP"),
            ("Port", "80"),
            ("DefaultActions.member.1.Type", "fixed-response"),
            (
                "DefaultActions.member.1.FixedResponseConfig.StatusCode",
                &DENIED_STATUS.to_string(),
            ),
            (
                "DefaultActions.member.1.FixedResponseConfig.ContentType",
                "text/plain",
            ),
            (
                "DefaultActions.member.1.FixedResponseConfig.MessageBody",
                DENIED_BODY,
            ),
        ],
    )
    .await;
    let listener_arn = element(&listener, "ListenerArn");
    assert!(
        !listener_arn.is_empty(),
        "setup: the created listener reports no ARN: {listener}"
    );
    elbv2(
        router,
        "CreateRule",
        &[
            ("ListenerArn", listener_arn.as_str()),
            ("Priority", "1"),
            ("Conditions.member.1.Field", "http-header"),
            (
                "Conditions.member.1.HttpHeaderConfig.HttpHeaderName",
                SECRET_HEADER,
            ),
            (
                "Conditions.member.1.HttpHeaderConfig.Values.member.1",
                SECRET_VALUE,
            ),
            ("Actions.member.1.Type", "fixed-response"),
            (
                "Actions.member.1.FixedResponseConfig.StatusCode",
                &MARKER_STATUS.to_string(),
            ),
            (
                "Actions.member.1.FixedResponseConfig.ContentType",
                "text/plain",
            ),
            (
                "Actions.member.1.FixedResponseConfig.MessageBody",
                MARKER_BODY,
            ),
        ],
    )
    .await;

    // The state the clock owes the load balancer, which a client waits for before sending
    // traffic: looked at until it holds.
    let deadline = Instant::now() + BUDGET;
    loop {
        let described = elbv2(
            router,
            "DescribeLoadBalancers",
            &[("LoadBalancerArns.member.1", arn.as_str())],
        )
        .await;
        if described.contains("<Code>active</Code>") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the load balancer never became active, last answer {described}"
        );
        ::tokio::time::sleep(LOOK_AGAIN).await;
    }
    (arn, published)
}

/// `cloudfront:CreateVpcOrigin` over the load balancer `endpoint_arn`, reached over HTTP alone,
/// polled until the VPC origin reports the terminal status the clock owes it. Answers its `Id`.
async fn deployed_vpc_origin(router: &MultiServiceRouter, endpoint_arn: &str) -> String {
    let body = format!(
        "<CreateVpcOriginRequest xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <VpcOriginEndpointConfig>\
         <Name>{VPC_ORIGIN}</Name><Arn>{endpoint_arn}</Arn>\
         <HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
         <OriginProtocolPolicy>http-only</OriginProtocolPolicy>\
         </VpcOriginEndpointConfig>\
         </CreateVpcOriginRequest>"
    );
    let created = cloudfront(
        router,
        "POST",
        &format!("/{API_VERSION}/vpc-origin"),
        Bytes::from(body),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "setup: CreateVpcOrigin must be accepted, got {} with {:?}",
        created.status, created.body
    );
    let id = element(&created.body, "Id");
    let deadline = Instant::now() + BUDGET;
    loop {
        let read = cloudfront(
            router,
            "GET",
            &format!("/{API_VERSION}/vpc-origin/{id}"),
            Bytes::new(),
        )
        .await;
        assert_eq!(
            read.status, 200,
            "setup: GetVpcOrigin must be served, got {} with {:?}",
            read.status, read.body
        );
        if opt_element(&read.body, "Status").as_deref() == Some("Deployed") {
            return id;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the VPC origin never reported Deployed, last answer {:?}",
            read.body
        );
        ::tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One distribution of the table: the case it stands for, the value its origin's custom header
/// carries, and what the load balancer's listener then answers its edge.
struct Distribution {
    case: &'static str,
    /// `CallerReference`, which is what makes this a distribution of its own.
    reference: &'static str,
    /// The value `Origin$CustomHeaders` adds to every origin request the edge makes.
    stated: &'static str,
    status: u16,
    body: &'static str,
    /// The `X-Cache` the edge reports for the answer it fetched.
    cached: &'static str,
}

/// The two distributions, over ONE VPC origin: one whose origin header the listener's rule
/// matches, and one whose header it does not.
const DISTRIBUTIONS: &[Distribution] = &[
    Distribution {
        case: "the distribution whose origin header the listener's rule requires",
        reference: "cf-vpc-origin-readers-admitted",
        stated: SECRET_VALUE,
        status: MARKER_STATUS,
        body: MARKER_BODY,
        cached: MISS,
    },
    Distribution {
        case: "the distribution whose origin header the listener's rule does not match",
        reference: "cf-vpc-origin-readers-refused",
        stated: "not-the-origin-secret",
        status: DENIED_STATUS,
        body: DENIED_BODY,
        cached: ERROR,
    },
];

/// WHICH reader of one distribution the client took the published address from.
struct Reader {
    case: &'static str,
    /// Whether the value comes from the create's own answer, from a read of the distribution, or
    /// from the account's listing.
    kind: ReaderKind,
}

/// The three projections of one record that report a distribution's published address.
#[derive(Clone, Copy)]
enum ReaderKind {
    Create,
    Get,
    List,
}

/// The readers: the create's answer, `GetDistribution`, and `ListDistributions`.
const READERS: &[Reader] = &[
    Reader {
        case: "the address the create answered with",
        kind: ReaderKind::Create,
    },
    Reader {
        case: "the address a read of the distribution reports",
        kind: ReaderKind::Get,
    },
    Reader {
        case: "the address the account's listing reports",
        kind: ReaderKind::List,
    },
];

/// `cloudfront:CreateDistribution` over the VPC origin `vpc_origin_id`, whose one origin names
/// the load balancer's published address and carries `row`'s own header value, polled until the
/// distribution reports `Deployed`. Answers its `(Id, DomainName)`.
async fn deployed_distribution(
    router: &MultiServiceRouter,
    published: &str,
    vpc_origin_id: &str,
    row: &Distribution,
) -> (String, String) {
    let reference = row.reference;
    let stated = row.stated;
    let body = format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{reference}</CallerReference>\
         <Origins><Quantity>1</Quantity><Items><Origin>\
         <Id>{ORIGIN_ID}</Id><DomainName>{published}</DomainName>\
         <CustomHeaders><Quantity>1</Quantity><Items><OriginCustomHeader>\
         <HeaderName>{SECRET_HEADER}</HeaderName><HeaderValue>{stated}</HeaderValue>\
         </OriginCustomHeader></Items></CustomHeaders>\
         <VpcOriginConfig><VpcOriginId>{vpc_origin_id}</VpcOriginId></VpcOriginConfig>\
         </Origin></Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>{ORIGIN_ID}</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <CachePolicyId>{CACHING_DISABLED}</CachePolicyId>\
         </DefaultCacheBehavior>\
         <Comment>a vpc origin read through every projection</Comment>\
         <Enabled>true</Enabled>\
         </DistributionConfig>"
    );
    let created = cloudfront(
        router,
        "POST",
        &format!("/{API_VERSION}/distribution"),
        Bytes::from(body),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {:?}: CreateDistribution must be accepted, got {} with {:?}",
        row.case, created.status, created.body
    );
    let (id, domain) = (
        element(&created.body, "Id"),
        element(&created.body, "DomainName"),
    );
    assert!(
        !id.is_empty() && !domain.is_empty(),
        "case {:?}: the created distribution reports no Id or DomainName: {:?}",
        row.case,
        created.body
    );
    let deadline = Instant::now() + BUDGET;
    loop {
        let read = cloudfront(
            router,
            "GET",
            &format!("/{API_VERSION}/distribution/{id}"),
            Bytes::new(),
        )
        .await;
        assert_eq!(
            read.status, 200,
            "case {:?}: GetDistribution must be served, got {} with {:?}",
            row.case, read.status, read.body
        );
        if opt_element(&read.body, "Status").as_deref() == Some("Deployed") {
            return (id, domain);
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: the distribution never reported Deployed, last answer {:?}",
            row.case,
            read.body
        );
        ::tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The address the reader `kind` publishes for the distribution `id`.
///
/// `created` is what the create itself answered, which is the one reader whose value cannot be
/// read again; the other two are asked of the service now.
async fn published_address(
    router: &MultiServiceRouter,
    kind: ReaderKind,
    id: &str,
    created: &str,
) -> String {
    match kind {
        ReaderKind::Create => created.to_string(),
        ReaderKind::Get => {
            let read = cloudfront(
                router,
                "GET",
                &format!("/{API_VERSION}/distribution/{id}"),
                Bytes::new(),
            )
            .await;
            assert_eq!(
                read.status, 200,
                "GetDistribution for {id} must be served, got {} with {:?}",
                read.status, read.body
            );
            element(&read.body, "DomainName")
        }
        ReaderKind::List => {
            let listed = cloudfront(
                router,
                "GET",
                &format!("/{API_VERSION}/distribution"),
                Bytes::new(),
            )
            .await;
            assert_eq!(
                listed.status, 200,
                "ListDistributions must be served, got {} with {:?}",
                listed.status, listed.body
            );
            // The listing's own projection of this record, scoped to the summary whose `Id` it
            // is, so the value read is that distribution's rather than the first one listed.
            blocks_of(&listed.body, "DistributionSummary")
                .into_iter()
                .find(|summary| element(summary, "Id") == id)
                .map(|summary| element(summary, "DomainName"))
                .unwrap_or_else(|| {
                    panic!("ListDistributions must carry a summary of {id}: {:?}", listed.body)
                })
        }
    }
}

/// The whole arrangement: two distributions over one VPC origin each publish the address of
/// their own edge socket, every projection of each record reports that same dialable value, and
/// a viewer that composes a URL from the value ANY of them reported is answered by the internal
/// load balancer through that distribution's own origin configuration.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_reader_of_a_vpc_origin_distribution_publishes_the_one_dialable_edge_address() {
    let (router, engine) = build_router();
    let (load_balancer_arn, published) = load_balancer(&router).await;
    let vpc_origin = deployed_vpc_origin(&router, &load_balancer_arn).await;

    let mut created: Vec<(&Distribution, String, String)> = Vec::new();
    for row in DISTRIBUTIONS {
        let (id, domain) = deployed_distribution(&router, &published, &vpc_origin, row).await;
        created.push((row, id, domain));
    }

    for (row, id, domain) in &created {
        let case = row.case;
        // The published value is an address this emulator ANSWERS on — a host carrying the port
        // its own socket answers on, and never a value with a URI path or a scheme inside it —
        // and it is the very socket this emulator opened for THIS distribution.
        assert!(
            is_published_edge_address(domain),
            "case {case:?}: expected an address this emulator answers on (host:port), got \
             {domain:?}"
        );
        assert_eq!(
            edge_listener_authority(&engine, id).as_deref(),
            Some(domain.as_str()),
            "case {case:?}: expected the published address to be the socket opened for {id}, got \
             {:?} against the published {domain:?}",
            edge_listener_authority(&engine, id)
        );
        // One address names ONE distribution: the other distribution of this table publishes an
        // address of its own.
        for (other, other_id, other_domain) in &created {
            if other_id == id {
                continue;
            }
            assert_ne!(
                domain, other_domain,
                "case {case:?}: expected an address of its own, got the one {:?} publishes \
                 ({other_domain:?})",
                other.case
            );
        }
    }

    for (row, id, created_domain) in &created {
        for reader in READERS {
            let case = format!("{} read through {}", row.case, reader.case);
            let domain = published_address(&router, reader.kind, id, created_domain).await;
            assert_eq!(
                &domain, created_domain,
                "case {case:?}: every reader of one distribution publishes the one address, got \
                 {domain:?} against the created {created_domain:?}"
            );
            // A viewer composes its URL from the value it read and dials it as given.
            let answered = dispatch(
                &router,
                "GET",
                &domain,
                &format!("http://{domain}{VIEWER_PATH}"),
                &[],
                Bytes::new(),
            )
            .await;
            assert_eq!(
                answered.status, row.status,
                "case {case:?}: expected HTTP {} from {domain}{VIEWER_PATH}, got {} with {:?}",
                row.status, answered.status, answered.body
            );
            assert!(
                answered.body.contains(row.body),
                "case {case:?}: expected the load balancer's own answer {:?} through the edge, \
                 got {:?}",
                row.body,
                answered.body
            );
            // The answer came through the EDGE, for this very request: what says the address
            // resolved to this distribution rather than to anything else.
            assert_eq!(
                answered.header("x-cache"),
                row.cached,
                "case {case:?}: expected the answer to be reported as the origin's ({:?}), got \
                 X-Cache {:?} with {:?}",
                row.cached,
                answered.header("x-cache"),
                answered.body
            );
        }
    }
}
