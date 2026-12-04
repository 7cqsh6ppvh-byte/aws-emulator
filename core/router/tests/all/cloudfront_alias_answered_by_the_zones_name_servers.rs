// SPDX-License-Identifier: CC0-1.0

//! The ALIAS a client points at a CloudFront distribution, FOLLOWED from inside this emulated
//! environment: the name servers the hosted zone is delegated to are asked for the alternate
//! domain name, over the wire, by a client that resolves the published host first.
//!
//! RULE: **an alias record set whose `AliasTarget` names a CloudFront distribution is answered
//! by the zone's own name servers as records of the QUERIED type under the ALIASED name — never
//! as a CNAME to the distribution and never as an empty answer — carrying the address that
//! distribution answers at.** `AliasTarget` is "information about the Amazon Web Services
//! resource, such as a CloudFront distribution … that you want to route traffic to", and
//! `AliasTarget$HostedZoneId` fixes the id for one ("CloudFront distribution: Specify
//! `Z2FDTNDATAQYW2`") while `AliasTarget$DNSName` is "the domain name that CloudFront assigned
//! when you created your distribution" — which in this emulator is the `host:port` that
//! distribution's own edge is served at. So an `A` query is answered with that endpoint's IPv4
//! address and an `AAAA` query with its IPv6 form, each under the alternate domain name, and
//! "Amazon Route 53 uses the value of TTL for the alias target" (`ResourceRecordSet$TTL`), which
//! for an alias to an Amazon Web Services resource is 60 seconds.
//!
//! Why it matters: an alternate domain name pointed at a distribution through an alias is the
//! documented way to serve a custom domain on CloudFront. A client that cannot resolve that name
//! reaches nothing behind it — the certificate presented for it, the content served through it —
//! and the failure looks like a DNS outage rather than a configuration error.
//!
//! Four services have to agree for the rule to hold, which is why this suite is here rather than
//! in one crate's own tests: CloudFront mints the distribution and publishes the address its edge
//! answers at, Route 53 holds the zone, its delegation set and the alias record sets, IAM owns the
//! role the client runs as and AWS Lambda runs that client. The client frames and reads the DNS
//! messages itself (the one relay this binary already owns,
//! [`crate::route53_delegated_zone_answers_a_relay::RELAY_SOURCE`]), so what is asserted is a real
//! exchange on a socket rather than a shape this emulator agreed with itself.
//!
//! The rows span what the rule generalises over: the record TYPE the alias carries and the query
//! asks about (`A`, type 1, and `AAAA`, type 28), and WHICH of the four published name servers the
//! client follows — a client may follow any of them. Every value asserted comes from the answers
//! themselves: the address from CloudFront's own create, the hosts from the zone's delegation set,
//! and the records from the exchange.

use std::net::IpAddr;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode, opt_element};
use crate::route53_delegated_zone_answers_a_relay::RELAY_SOURCE;

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// CloudFront's control-plane host and API version, and Route 53's own.
const CLOUDFRONT_HOST: &str = "cloudfront.amazonaws.com";
const CLOUDFRONT_API: &str = "2020-05-31";
const ROUTE53_HOST: &str = "route53.amazonaws.com";
const ROUTE53_API: &str = "2013-04-01";
const ROUTE53_XMLNS: &str = "https://route53.amazonaws.com/doc/2013-04-01/";

/// The hosted zone id `AliasTarget$HostedZoneId` fixes for every CloudFront distribution:
/// "CloudFront distribution: Specify `Z2FDTNDATAQYW2`".
const CLOUDFRONT_ALIAS_ZONE: &str = "Z2FDTNDATAQYW2";

/// The zone the alternate domain name lives in: a second-level domain RFC 2606 §3 reserves for
/// documentation, so the suite claims nobody's name.
const ZONE: &str = "cdn-alias.example.com";

/// The alternate domain name the distribution is fronted by, inside [`ZONE`].
const ALTERNATE_DOMAIN: &str = "www.cdn-alias.example.com";

/// The origin the distribution names: a host RFC 2606 §3 reserves for documentation. Nothing here
/// fetches from it — what is asserted is the DNS answer for the alternate domain name.
const ORIGIN_HOST: &str = "origin.example.com";

/// The AWS-managed cache policy `Managed-CachingDisabled`, which every create here names so the
/// configuration is one CloudFront admits.
const CACHING_DISABLED: &str = "4135ea2d-6df8-44a3-9df3-4b5a84be39ad";

/// The DNS type codes a query asks about: RFC 1035 §3.2.2 numbers `A`, RFC 3596 §2.1 `AAAA`.
const TYPE_A: u64 = 1;
/// See [`TYPE_A`].
const TYPE_AAAA: u64 = 28;

/// The response code an authoritative answer carries, as RFC 1035 §4.1.1 numbers it.
const RCODE_NOERROR: u64 = 0;

/// The TTL an answer for an alias to an Amazon Web Services resource carries: such a target is no
/// record set of this zone and holds no TTL of its own to read.
const ALIAS_ANSWER_TTL: u64 = 60;

/// The `ChangeInfo$Status` a change batch reaches once every name server holds it.
const INSYNC: &str = "INSYNC";

/// What the stack declares, and what the relay it deploys is configured with.
const STACK: &str = "xsvc-cloudfront-alias";
/// See [`STACK`].
const ROLE: &str = "CdnAliasRelayRole";
/// See [`STACK`].
const RUNTIME: &str = "python3.12";
/// See [`STACK`].
const HANDLER: &str = "index.handler";
/// See [`STACK`]. Generous: no assertion here measures a span, and the invocation's own timeout is
/// the only bound on the client's waits.
const FUNCTION_TIMEOUT: u64 = 120;
/// See [`STACK`].
const FUNCTION_MEMORY_MB: u64 = 1_024;

/// The status a stack that was created reports, and the suffix of every status still in flight.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
/// See [`CREATE_COMPLETE`].
const IN_PROGRESS: &str = "_IN_PROGRESS";

/// How long this suite looks for work a service's own clock owes — the stack settling, the
/// function becoming active, the change batch reaching every name server — and how often it looks
/// again. Nothing here sleeps for a fixed span: every wait is for the CONDITION, and the deadline
/// is generous, far past what any step takes, so a loaded host cannot decide an outcome.
const LOOK: Duration = Duration::from_millis(50);
/// See [`LOOK`].
const DEADLINE: Duration = Duration::from_secs(180);

/// The assembled emulator, on ONE engine, exactly as the router mounts it: the services that own
/// the distribution, the zone, the role and the function all read and write the same records.
fn build_router() -> MultiServiceRouter {
    let engine = std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The signature is never checked here, as in every other suite of this crate; the credential
    // scope is what routes a request.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in [`REGION`], which is
/// what routes the request.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One call over a restXml wire, addressed to `host` and signed for `service`.
async fn call(
    router: &MultiServiceRouter,
    service: &str,
    host: &str,
    method: &str,
    path: &str,
    body: &str,
) -> (u16, String) {
    let request = ::http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header(::http::header::HOST, host)
        .header(::http::header::AUTHORIZATION, authorization(service))
        .header(::http::header::CONTENT_TYPE, "application/xml")
        .body(Bytes::from(body.to_owned()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).into_owned())
}

/// One CloudFront control-plane call.
async fn cloudfront(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: &str,
) -> (u16, String) {
    call(router, "cloudfront", CLOUDFRONT_HOST, method, path, body).await
}

/// One Route 53 call.
async fn route53(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: &str,
) -> (u16, String) {
    call(router, "route53", ROUTE53_HOST, method, path, body).await
}

/// One form-encoded call over an `awsQuery` wire, as its status and its XML body.
async fn form_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = ::http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header(::http::header::HOST, host.clone())
        .header(::http::header::AUTHORIZATION, authorization(signing_name))
        .header(
            ::http::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).into_owned())
}

/// One AWS Lambda `restJson1` call, as its status and its parsed body.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let host = format!("lambda.{REGION}.amazonaws.com");
    let payload = body.map_or_else(Vec::new, |document| document.to_string().into_bytes());
    let request = ::http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header(::http::header::HOST, host.clone())
        .header(::http::header::AUTHORIZATION, authorization("lambda"))
        .header(::http::header::CONTENT_TYPE, "application/json")
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or_else(|_| {
            Value::String(String::from_utf8_lossy(response.body()).into_owned())
        })
    };
    (status, parsed)
}

/// Every `<NameServer>` the body carries, in the order it lists them.
fn published_name_servers(body: &str) -> Vec<String> {
    let mut hosts = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find("<NameServer>") {
        let after = &rest[start + "<NameServer>".len()..];
        let Some(end) = after.find("</NameServer>") else {
            break;
        };
        hosts.push(after[..end].to_string());
        rest = &after[end..];
    }
    hosts
}

/// The `DistributionConfig` the create submits: one origin and one cache behaviour.
///
/// The alternate domain name is NOT declared on the distribution, because declaring one is a
/// statement about the certificate a viewer is served over
/// (`DistributionConfig$Aliases`, which CloudFront admits only with a `ViewerCertificate` that
/// validates the authorization to use that name) and nothing in a DNS answer depends on it: what
/// Route 53 answers for a name is the record set the zone holds at it.
fn config_xml(reference: &str) -> String {
    format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{CLOUDFRONT_API}/\">\
         <CallerReference>{reference}</CallerReference>\
         <Origins><Quantity>1</Quantity><Items><Origin>\
         <Id>only</Id><DomainName>{ORIGIN_HOST}</DomainName>\
         <CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
         <OriginProtocolPolicy>https-only</OriginProtocolPolicy></CustomOriginConfig>\
         </Origin></Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>only</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <CachePolicyId>{CACHING_DISABLED}</CachePolicyId>\
         </DefaultCacheBehavior>\
         <Comment>a distribution fronted by a name of the account's own zone</Comment>\
         <Enabled>true</Enabled>\
         </DistributionConfig>"
    )
}

/// The estate the test asks from: the emulator, the address the distribution answers at, the hosts
/// the zone is delegated to, and the client that follows the delegation.
struct Estate {
    router: MultiServiceRouter,
    /// `Distribution$DomainName`: the address CloudFront published for this distribution.
    published: String,
    /// The hosts the zone's delegation set publishes, in the order the create listed them.
    hosts: Vec<String>,
    /// The name Lambda holds the deployed client under.
    function: String,
}

/// Stand the estate up: the distribution, the zone, the two alias record sets at the alternate
/// domain name, and the client that queries the zone's name servers.
async fn estate() -> Estate {
    let router = build_router();

    // The distribution, and the address CloudFront publishes for it.
    let (status, created) = cloudfront(
        &router,
        "POST",
        &format!("/{CLOUDFRONT_API}/distribution"),
        &config_xml(STACK),
    )
    .await;
    assert_eq!(
        status, 201,
        "CreateDistribution must answer 201, got {status} with {created}"
    );
    let published = element(&created, "DomainName");
    assert!(
        published.parse::<::std::net::SocketAddr>().is_ok(),
        "expected the published DomainName to be an address this emulator answers on \
         (host:port), got {published:?}"
    );

    // The zone the alternate domain name lives in, and the servers it is delegated to.
    let (status, zone) = route53(
        &router,
        "POST",
        &format!("/{ROUTE53_API}/hostedzone"),
        &format!(
            "<CreateHostedZoneRequest xmlns=\"{ROUTE53_XMLNS}\"><Name>{ZONE}</Name>\
             <CallerReference>{STACK}</CallerReference></CreateHostedZoneRequest>"
        ),
    )
    .await;
    assert_eq!(
        status, 201,
        "CreateHostedZone must answer 201, got {status} with {zone}"
    );
    let zone_id = element(&zone, "Id")
        .trim_start_matches("/hostedzone/")
        .to_string();
    let hosts = published_name_servers(&zone);
    assert!(
        hosts.len() >= 4,
        "the create must publish the zone's four name servers, got {hosts:?}"
    );

    // The alias record sets a client writes to front the distribution with its own name: one per
    // address family, each naming the distribution through the id CloudFront publishes for every
    // one of them, with no TTL and no ResourceRecords of their own.
    let changes: String = ["A", "AAAA"]
        .iter()
        .map(|rr_type| {
            format!(
                "<Change><Action>UPSERT</Action><ResourceRecordSet>\
                 <Name>{ALTERNATE_DOMAIN}</Name><Type>{rr_type}</Type><AliasTarget>\
                 <HostedZoneId>{CLOUDFRONT_ALIAS_ZONE}</HostedZoneId>\
                 <DNSName>{published}</DNSName>\
                 <EvaluateTargetHealth>false</EvaluateTargetHealth></AliasTarget>\
                 </ResourceRecordSet></Change>"
            )
        })
        .collect();
    let (status, submitted) = route53(
        &router,
        "POST",
        &format!("/{ROUTE53_API}/hostedzone/{zone_id}/rrset"),
        &format!(
            "<ChangeResourceRecordSetsRequest xmlns=\"{ROUTE53_XMLNS}\"><ChangeBatch>\
             <Comment>the alternate domain name of a distribution</Comment>\
             <Changes>{changes}</Changes></ChangeBatch>\
             </ChangeResourceRecordSetsRequest>"
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "ChangeResourceRecordSets must be served, got {status} with {submitted}"
    );
    // The change is followed to the state in which every name server of the zone holds it, which
    // is the state a client resolves the name in.
    let change_id = element(&submitted, "Id")
        .trim_start_matches("/change/")
        .to_string();
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let (status, read) = route53(
            &router,
            "GET",
            &format!("/{ROUTE53_API}/change/{change_id}"),
            "",
        )
        .await;
        assert_eq!(
            status, 200,
            "GetChange must be served, got {status} with {read}"
        );
        if element(&read, "Status") == INSYNC {
            break;
        }
        assert!(
            Instant::now() < giving_up_at,
            "the change {change_id} must reach {INSYNC}, last read {read}"
        );
        tokio::time::sleep(LOOK).await;
    }

    // The client itself, deployed by CloudFormation because that is what archives the handler
    // into a deployment package.
    let function = format!("{STACK}-relay");
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": format!("{STACK}-role"),
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"Service": "lambda.amazonaws.com"},
                            "Action": "sts:AssumeRole",
                        }],
                    },
                },
            },
            "Relay": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": function.clone(),
                    "Runtime": RUNTIME,
                    "Handler": HANDLER,
                    "Role": {"Fn::GetAtt": [ROLE, "Arn"]},
                    "Timeout": FUNCTION_TIMEOUT,
                    "MemorySize": FUNCTION_MEMORY_MB,
                    "Code": {"ZipFile": RELAY_SOURCE},
                },
            },
        },
    })
    .to_string();
    let (status, answered) = form_call(
        &router,
        "cloudformation",
        "2010-05-15",
        "CreateStack",
        &[
            ("StackName", STACK),
            ("TemplateBody", &template),
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateStack must be accepted, got {status} with {answered}"
    );
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let (_status, described) = form_call(
            &router,
            "cloudformation",
            "2010-05-15",
            "DescribeStacks",
            &[("StackName", STACK)],
        )
        .await;
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        if reported == CREATE_COMPLETE {
            break;
        }
        assert!(
            reported.ends_with(IN_PROGRESS) && Instant::now() < giving_up_at,
            "the stack must reach {CREATE_COMPLETE}, last reported {reported:?} with {described}"
        );
        tokio::time::sleep(LOOK).await;
    }
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let (_status, configuration) = lambda(
            &router,
            "GET",
            &format!("/2015-03-31/functions/{function}/configuration"),
            None,
        )
        .await;
        if configuration["State"].as_str() == Some("Active") {
            break;
        }
        assert!(
            Instant::now() < giving_up_at,
            "Lambda must report the client Active, last read {configuration}"
        );
        tokio::time::sleep(LOOK).await;
    }

    Estate {
        router,
        published,
        hosts,
        function,
    }
}

/// Run the client with `probes` — each `{server, name, type}` — and answer the replies it
/// reported, one per probe.
async fn relayed(estate: &Estate, case: &str, probes: Vec<Value>) -> Vec<Value> {
    let asked = probes.len();
    let (status, answered) = lambda(
        &estate.router,
        "POST",
        &format!("/2015-03-31/functions/{}/invocations", estate.function),
        Some(&json!({ "probes": probes })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the invocation must be served, got {status} with {answered}"
    );
    assert!(
        answered.get("errorMessage").is_none(),
        "case {case:?}: the handler must run to completion, got {answered}"
    );
    let replies: Vec<Value> = answered["replies"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the client must report its replies, got {answered}"))
        .clone();
    assert_eq!(
        replies.len(),
        asked,
        "case {case:?}: the client must report one reply per probe, got {answered}"
    );
    for reply in &replies {
        assert_eq!(
            reply["ok"].as_bool(),
            Some(true),
            "case {case:?}: the client must exchange the query rather than fail before it is \
             sent, got {reply}"
        );
    }
    replies
}

/// The address the distribution answers at, as each family names it: the host of the published
/// `host:port` itself, and its IPv6 form — the IPv4-mapped address of RFC 4291 §2.5.5.2 for an
/// IPv4 endpoint, which names the same interface and the same socket.
fn addresses_of(published: &str) -> (IpAddr, IpAddr) {
    let address: ::std::net::SocketAddr = published
        .parse()
        .unwrap_or_else(|error| panic!("the published address {published:?} must parse: {error}"));
    match address.ip() {
        IpAddr::V4(address) => (IpAddr::V4(address), IpAddr::V6(address.to_ipv6_mapped())),
        IpAddr::V6(address) => (
            address
                .to_ipv4_mapped()
                .map_or(IpAddr::V6(address), IpAddr::V4),
            IpAddr::V6(address),
        ),
    }
}

/// The whole rule: every published name server answers the alternate domain name, for `A` and for
/// `AAAA`, with records of the type asked about under that name carrying the distribution's own
/// address.
#[tokio::test]
async fn an_alias_to_a_distribution_is_answered_by_every_name_server_of_the_zone() {
    let estate = estate().await;
    let (ipv4, ipv6) = addresses_of(&estate.published);

    for host in &estate.hosts {
        let probes = vec![
            json!({ "server": host, "name": ALTERNATE_DOMAIN, "type": TYPE_A }),
            json!({ "server": host, "name": ALTERNATE_DOMAIN, "type": TYPE_AAAA }),
        ];
        let replies = relayed(&estate, host, probes).await;
        let rows: &[(&str, u64, IpAddr)] = &[
            ("an A query for the alternate domain name", TYPE_A, ipv4),
            ("an AAAA query for the same name", TYPE_AAAA, ipv6),
        ];
        for ((case, asked_type, expected), reply) in rows.iter().zip(&replies) {
            let case = format!("{case} followed through {host}");
            assert_eq!(
                reply["rcode"].as_u64(),
                Some(RCODE_NOERROR),
                "case {case:?}: expected NOERROR, got {reply}"
            );
            assert_eq!(
                reply["authoritative"].as_bool(),
                Some(true),
                "case {case:?}: the zone's own name server answers with authority, got {reply}"
            );
            let records = reply["answers"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert!(
                !records.is_empty(),
                "case {case:?}: an alias to a distribution is answered with records of the type \
                 asked about, never with an empty answer, got {reply}"
            );
            for record in &records {
                assert!(
                    record["name"]
                        .as_str()
                        .unwrap_or_default()
                        .eq_ignore_ascii_case(ALTERNATE_DOMAIN),
                    "case {case:?}: the record is answered under the aliased name \
                     {ALTERNATE_DOMAIN}, got {reply}"
                );
                assert_eq!(
                    record["type"].as_u64(),
                    Some(*asked_type),
                    "case {case:?}: the record carries the type asked about, never a CNAME to the \
                     distribution, got {reply}"
                );
                assert_eq!(
                    record["ttl"].as_u64(),
                    Some(ALIAS_ANSWER_TTL),
                    "case {case:?}: the record carries the alias answer's TTL, got {reply}"
                );
            }
            // The record data as the client read the octets off the wire, parsed as the address it
            // is: what the answer must carry is the ADDRESS the distribution answers at, not one
            // spelling of it.
            let values: Vec<IpAddr> = records
                .iter()
                .filter_map(|record| record["value"].as_str()?.parse::<IpAddr>().ok())
                .collect();
            assert_eq!(
                values,
                vec![*expected],
                "case {case:?}: expected the address the distribution answers at ({expected}), \
                 got {reply}"
            );
        }
    }
}
