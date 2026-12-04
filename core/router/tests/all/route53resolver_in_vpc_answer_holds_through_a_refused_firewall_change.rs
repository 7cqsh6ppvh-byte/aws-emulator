// SPDX-License-Identifier: CC0-1.0

//! What the Amazon-provided resolver of a VPC answers a query asked INSIDE that VPC while the
//! account's DNS Firewall is being edited — including the edits the service REFUSES.
//!
//! RULE: a query a client inside a VPC sends to the Amazon-provided resolver is answered by
//! composing only the records the service ADMITTED for that VPC — the rules of the DNS Firewall
//! rule groups associated with it first, in priority order, a matched `BLOCK` answering its own
//! `BlockResponse` way and a matched `ALERT` changing no answer, then the private hosted zones
//! associated with it, then what the public namespace fixes — so a request the service refuses
//! (`CreateFirewallRule` at a priority a rule of the group already holds, which
//! `CreateFirewallRule$Priority`'s doc forbids with "you must specify a unique priority for each
//! rule in a rule group"; `DeleteFirewallDomainList` of a list a rule still matches against,
//! which is not a state transition the service makes) writes nothing and therefore changes no
//! answer: the name the refused rule named keeps resolving out of its zone, and the name the
//! undeleted list covers keeps being blocked.
//!
//! Only an assembled emulator can pin it, and only from inside the VPC: Amazon EC2 owns the VPC,
//! its subnet and the interface the queries leave from, Route 53 owns the private hosted zone and
//! its record sets, Route 53 Resolver owns the rule group, its domain lists, its rules and the
//! association that brings them to the VPC, CloudFormation and IAM deploy the querier, AWS Lambda
//! runs it in the VPC, and no API reports what the resolver answers — the answer itself is the
//! only evidence.
//!
//! Every name is asked in THREE phases — before any firewall object exists, while the admitted
//! rules decide, and again after both refusals have been answered — so what is asserted is the
//! DIFFERENCE the admitted configuration makes and the absence of any difference the refused
//! calls make, never one static answer.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{elements, form_encode, opt_element};
// The querier is the one the sibling in-VPC firewall suites drive, so every suite reading this
// resolver reads it through the same DNS framing.
use crate::route53profiles_firewall_in_vpc_resolution::PROBE_HANDLER;

/// The Region every request here is signed for.
const REGION: &str = "us-west-2";

/// The EC2 API version an `ec2Query` form body names.
const EC2_API_VERSION: &str = "2016-11-15";

/// The network the querier sits in, and the address of the VPC's own resolver: "the reserved IP
/// address at the base of the VPC network range plus two"
/// (`ModifyVpcAttributeRequest$EnableDnsSupport`).
const VPC_CIDR: &str = "10.86.0.0/16";
/// See [`VPC_CIDR`].
const SUBNET_CIDR: &str = "10.86.1.0/24";
/// See [`VPC_CIDR`].
const AVAILABILITY_ZONE: &str = "us-west-2a";
/// See [`VPC_CIDR`].
const RANGE_RESOLVER: &str = "10.86.0.2";

/// The private hosted zone associated with the VPC, and the TTL its record sets carry — inside
/// `ResourceRecordSet$TTL`'s modelled `0..=172800`.
const ZONE: &str = "refusals.internal";
/// See [`ZONE`].
const RECORD_TTL: u64 = 60;

/// The names the zone holds a record set at, and the address each one holds: a name no rule of
/// the group covers, the name the rule ADMITTED at the contested priority blocks, the name the
/// rule REFUSED at that same priority was to have blocked, the name the rule whose domain list
/// cannot be deleted blocks, and the name an `ALERT` rule matches without blocking.
const CONTROL_NAME: &str = "control.refusals.internal";
/// See [`CONTROL_NAME`].
const CONTROL_ADDRESS: &str = "10.86.1.20";
/// See [`CONTROL_NAME`].
const HELD_NAME: &str = "held.refusals.internal";
/// See [`CONTROL_NAME`].
const HELD_ADDRESS: &str = "10.86.1.21";
/// See [`CONTROL_NAME`].
const LOST_NAME: &str = "lost.refusals.internal";
/// See [`CONTROL_NAME`].
const LOST_ADDRESS: &str = "10.86.1.22";
/// See [`CONTROL_NAME`].
const KEPT_NAME: &str = "kept.refusals.internal";
/// See [`CONTROL_NAME`].
const KEPT_ADDRESS: &str = "10.86.1.23";
/// See [`CONTROL_NAME`].
const ALERTED_NAME: &str = "alerted.refusals.internal";
/// See [`CONTROL_NAME`].
const ALERTED_ADDRESS: &str = "10.86.1.24";

/// A public name under no zone of the VPC whose existence and address a DNS standard fixes: a
/// second-level domain RFC 2606 §3 reserves for documentation, published at the first address of
/// the block RFC 5737 §3 reserves for the same purpose (TEST-NET-1). The one row that shows the
/// resolver resolving a name no record of this account holds at all.
const DOCUMENTATION_DOMAIN: &str = "example.com";
/// See [`DOCUMENTATION_DOMAIN`].
const DOCUMENTATION_ADDRESS: &str = "192.0.2.1";

/// The one priority two rules of the group contend for, and the priorities the other two rules
/// hold. All inside `CreateFirewallRule$Priority`'s integer, and distinct per rule because the
/// service admits one rule per priority in a group.
const CONTESTED_PRIORITY: u64 = 300;
/// See [`CONTESTED_PRIORITY`].
const KEPT_PRIORITY: u64 = 400;
/// See [`CONTESTED_PRIORITY`].
const ALERTED_PRIORITY: u64 = 500;

/// The `Priority` the rule group is associated with the VPC at: inside the band
/// `AssociateFirewallRuleGroup$Priority`'s doc publishes ("the allowed values for Priority are
/// between 100 and 9900").
const ASSOCIATION_PRIORITY: u64 = 101;

/// The DNS record types a probe asks for, as RFC 1035 numbers them.
const TYPE_A: u64 = 1;
/// See [`TYPE_A`].
const TYPE_AAAA: u64 = 28;

/// The response codes a reply carries, as RFC 1035 §4.1.1 numbers them.
const RCODE_NOERROR: u64 = 0;
/// See [`RCODE_NOERROR`].
const RCODE_NXDOMAIN: u64 = 3;

/// The service error code the refusal of a priority a rule of the group already holds carries,
/// and the one the refusal of a domain list a rule still matches against carries.
const CODE_PRIORITY_IN_USE: &str = "RSLVR-02203";
/// See [`CODE_PRIORITY_IN_USE`].
const CODE_DOMAIN_LIST_IN_USE: &str = "RSLVR-02304";

/// The stack, the execution role and the function that carry the querier.
const STACK: &str = "xsvc-r53r-refusals";
/// See [`STACK`].
const EXEC_ROLE: &str = "xsvc-r53r-refusals-exec";
/// See [`STACK`].
const FUNCTION: &str = "xsvc-r53r-refusals-probe";

/// The `StackStatus` the querier's stack must reach, and the suffix of every status that is an
/// operation still in flight.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
/// See [`CREATE_COMPLETE`].
const IN_PROGRESS: &str = "_IN_PROGRESS";

/// The terminal status a rule group, a rule, a domain list and a rule-group association report
/// once the work their create started is done.
const COMPLETE: &str = "COMPLETE";

/// The status a submitted record-set change reports once it has propagated, which is when a
/// client treats the records as published.
const INSYNC: &str = "INSYNC";

/// How long one invocation of the querier is given, as the function's own `Timeout`, and the
/// memory it is configured for. Both generous: what is under test is what the resolver answers,
/// never how fast an interpreter gets through one run.
const FUNCTION_TIMEOUT: u64 = 120;
/// See [`FUNCTION_TIMEOUT`].
const FUNCTION_MEMORY: u64 = 1_024;

/// How often to look while waiting for work a service's own clock owes — a stack settling, a
/// function reaching `Active`, a change propagating, an association settling — and how long to
/// keep looking. Nothing here sleeps for a fixed span: every wait is for the CONDITION, and the
/// deadline is generous, far past what any step takes, so a loaded host cannot decide an outcome.
const LOOK: Duration = Duration::from_millis(25);
/// See [`LOOK`].
const DEADLINE: Duration = Duration::from_secs(180);

/// The emulator as it is ASSEMBLED, on one engine: every service this suite drives is the one the
/// router mounts, so the firewall the resolver consults is the one Route 53 Resolver registered
/// when it was mounted.
fn build_router() -> MultiServiceRouter {
    let engine = std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The signature is never checked here, as in every other suite of this crate; the credential
    // scope is what routes a request.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One form-encoded (`ec2Query` / `awsQuery`) call, as its status and its XML body.
async fn form_call(
    router: &MultiServiceRouter,
    service: &str,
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
    let host = format!("{service}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header(http::header::HOST, host)
        .header(http::header::AUTHORIZATION, authorization(service))
        .header(
            http::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).into_owned(),
    )
}

/// One Amazon EC2 action that must be served, as its XML body.
async fn ec2(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    let (status, body) = form_call(router, "ec2", EC2_API_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "setup: Amazon EC2 {action} must be served, got {status} with {body}"
    );
    body
}

/// One CloudFormation action, as its status and its XML body.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    form_call(router, "cloudformation", "2010-05-15", action, members).await
}

/// One Route 53 call over its `restXml` wire, as its status and its body.
async fn route53(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: &str,
) -> (u16, String) {
    let host = "route53.amazonaws.com";
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header(http::header::HOST, host)
        .header(http::header::AUTHORIZATION, authorization("route53"))
        .header(http::header::CONTENT_TYPE, "application/xml")
        .body(Bytes::from(body.to_owned()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).into_owned(),
    )
}

/// One Route 53 Resolver call over its `awsJson1_1` wire, as its status and its parsed body.
async fn resolver(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let host = format!("route53resolver.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header(http::header::HOST, host)
        .header(http::header::AUTHORIZATION, authorization("route53resolver"))
        .header(http::header::CONTENT_TYPE, "application/x-amz-json-1.1")
        .header("x-amz-target", format!("Route53Resolver.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// One Route 53 Resolver call that must be served, as its parsed body.
async fn resolver_ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, answered) = resolver(router, operation, body).await;
    assert_eq!(
        status, 200,
        "setup: Route 53 Resolver {operation} must be served, got {status} with {answered}"
    );
    answered
}

/// One AWS Lambda `restJson1` call, as its status, its headers and its parsed body.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, http::HeaderMap, Value) {
    let host = format!("lambda.{REGION}.amazonaws.com");
    let payload = body.map_or_else(Vec::new, |document| document.to_string().into_bytes());
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header(http::header::HOST, host)
        .header(http::header::AUTHORIZATION, authorization("lambda"))
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    let parsed: Value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).into_owned()))
    };
    (parts.status.as_u16(), parts.headers, parsed)
}

/// The string member `member` of `document`.
fn string_of(document: &Value, member: &str) -> String {
    document
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("setup: {document} must report {member}"))
        .to_string()
}

/// The estate every phase queries from: the assembled emulator, the VPC the querier sits in, and
/// the function Lambda holds the querier under.
struct Estate {
    router: MultiServiceRouter,
    /// `Vpc$VpcId`, which the zone and the rule group are both associated with.
    vpc: String,
}

/// Stand up the network, the private hosted zone with the record sets the rows ask for, and the
/// querier attached to the VPC.
async fn estate() -> Estate {
    let router = build_router();

    let created = ec2(&router, "CreateVpc", &[("CidrBlock", VPC_CIDR)]).await;
    let vpc = opt_element(&created, "vpcId")
        .unwrap_or_else(|| panic!("setup: CreateVpc must mint a VPC, got {created}"));
    let answered = ec2(
        &router,
        "CreateSubnet",
        &[
            ("VpcId", vpc.as_str()),
            ("CidrBlock", SUBNET_CIDR),
            ("AvailabilityZone", AVAILABILITY_ZONE),
        ],
    )
    .await;
    let subnet = opt_element(&answered, "subnetId")
        .unwrap_or_else(|| panic!("setup: CreateSubnet must mint a subnet, got {answered}"));
    let answered = ec2(
        &router,
        "CreateSecurityGroup",
        &[
            ("VpcId", vpc.as_str()),
            ("GroupName", &format!("{STACK}-group")),
            ("GroupDescription", "the group the querier sits in"),
        ],
    )
    .await;
    let group = opt_element(&answered, "groupId")
        .unwrap_or_else(|| panic!("setup: CreateSecurityGroup must mint a group, got {answered}"));
    // The Amazon-provided DNS server resolves queries in the VPC only while DNS support is on,
    // and the hostnames of the VPC exist only while hostnames are on.
    for attribute in ["EnableDnsSupport", "EnableDnsHostnames"] {
        ec2(
            &router,
            "ModifyVpcAttribute",
            &[
                ("VpcId", vpc.as_str()),
                (&format!("{attribute}.Value"), "true"),
            ],
        )
        .await;
    }

    plant_the_zone(&router, &vpc).await;
    deploy(&router, &subnet, &group).await;
    wait_until_active(&router).await;

    Estate { router, vpc }
}

/// Create the private hosted zone associated with `vpc`, write the rows' record sets into it, and
/// wait for the change that wrote them to propagate.
async fn plant_the_zone(router: &MultiServiceRouter, vpc: &str) {
    let (status, created) = route53(
        router,
        "POST",
        "/2013-04-01/hostedzone",
        &format!(
            "<CreateHostedZoneRequest xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
             <Name>{ZONE}</Name><CallerReference>{STACK}</CallerReference>\
             <HostedZoneConfig><PrivateZone>true</PrivateZone></HostedZoneConfig>\
             <VPC><VPCRegion>{REGION}</VPCRegion><VPCId>{vpc}</VPCId></VPC>\
             </CreateHostedZoneRequest>"
        ),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: CreateHostedZone must answer 201, got {status} with {created}"
    );
    let zone = opt_element(&created, "Id")
        .unwrap_or_else(|| panic!("setup: the create must answer the zone's Id, got {created}"))
        .trim_start_matches("/hostedzone/")
        .to_string();

    let changes = [
        (CONTROL_NAME, CONTROL_ADDRESS),
        (HELD_NAME, HELD_ADDRESS),
        (LOST_NAME, LOST_ADDRESS),
        (KEPT_NAME, KEPT_ADDRESS),
        (ALERTED_NAME, ALERTED_ADDRESS),
    ]
    .map(|(name, address)| {
        format!(
            "<Change><Action>CREATE</Action><ResourceRecordSet><Name>{name}</Name><Type>A</Type>\
             <TTL>{RECORD_TTL}</TTL><ResourceRecords><ResourceRecord><Value>{address}</Value>\
             </ResourceRecord></ResourceRecords></ResourceRecordSet></Change>"
        )
    })
    .join("");
    let (status, submitted) = route53(
        router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone}/rrset"),
        &format!(
            "<ChangeResourceRecordSetsRequest \
             xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
             <ChangeBatch><Comment>the names the rows ask about</Comment><Changes>{changes}\
             </Changes></ChangeBatch></ChangeResourceRecordSetsRequest>"
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: ChangeResourceRecordSets must be served, got {status} with {submitted}"
    );
    let change = opt_element(&submitted, "Id")
        .unwrap_or_else(|| panic!("setup: the batch must answer ChangeInfo.Id, got {submitted}"))
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_string();

    // A client treats the records as published once the change has propagated, so this looks for
    // that STATUS rather than for a span of the clock.
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let (status, read) =
            route53(router, "GET", &format!("/2013-04-01/change/{change}"), "").await;
        assert_eq!(
            status, 200,
            "setup: GetChange must be served, got {status} with {read}"
        );
        if opt_element(&read, "Status").as_deref() == Some(INSYNC) {
            return;
        }
        assert!(
            Instant::now() < giving_up_at,
            "setup: the change {change} must reach {INSYNC}, last read {read}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// Deploy the querier: the execution role and the function ATTACHED to the VPC. The inline source
/// is archived into the deployment package by CloudFormation, which is how a function whose
/// handler is written here comes to exist.
async fn deploy(router: &MultiServiceRouter, subnet: &str, group: &str) {
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "ExecRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": EXEC_ROLE,
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"Service": "lambda.amazonaws.com"},
                            "Action": "sts:AssumeRole",
                        }],
                    },
                    // The interface calls attaching a function to a VPC takes, which is what the
                    // managed `AWSLambdaVPCAccessExecutionRole` policy grants.
                    "Policies": [{
                        "PolicyName": "vpc-access",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Action": [
                                    "logs:CreateLogGroup",
                                    "logs:CreateLogStream",
                                    "logs:PutLogEvents",
                                    "ec2:CreateNetworkInterface",
                                    "ec2:DescribeNetworkInterfaces",
                                    "ec2:DeleteNetworkInterface",
                                ],
                                "Resource": "*",
                            }],
                        },
                    }],
                },
            },
            "Probe": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": FUNCTION,
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": {"Fn::GetAtt": ["ExecRole", "Arn"]},
                    "Timeout": FUNCTION_TIMEOUT,
                    "MemorySize": FUNCTION_MEMORY,
                    "VpcConfig": {
                        "SubnetIds": [subnet],
                        "SecurityGroupIds": [group],
                    },
                    "Code": {"ZipFile": PROBE_HANDLER},
                },
            },
        },
    })
    .to_string();
    let (status, answered) = cloudformation(
        router,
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
        "setup: CreateStack({STACK:?}) must be accepted, got {status} with {answered}"
    );
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let (status, described) =
            cloudformation(router, "DescribeStacks", &[("StackName", STACK)]).await;
        assert_eq!(
            status, 200,
            "setup: DescribeStacks({STACK:?}) must be served, got {status} with {described}"
        );
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        if reported == CREATE_COMPLETE {
            return;
        }
        if !reported.is_empty() && !reported.ends_with(IN_PROGRESS) {
            let (_, events) =
                cloudformation(router, "DescribeStackEvents", &[("StackName", STACK)]).await;
            panic!(
                "setup: the stack must reach {CREATE_COMPLETE}, it reports {reported:?} with \
                 resource failures {:?}",
                elements(&events, "ResourceStatusReason")
            );
        }
        assert!(
            Instant::now() < giving_up_at,
            "setup: the stack must finish, it still reports {reported:?}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// Wait until Lambda reports the querier `Active`, which is when it can be invoked, and hold it
/// to being attached to the VPC its queries have to leave from.
async fn wait_until_active(router: &MultiServiceRouter) {
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let (_, _, configuration) = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{FUNCTION}/configuration"),
            None,
        )
        .await;
        if configuration["State"].as_str() == Some("Active") {
            assert!(
                configuration["VpcConfig"]["VpcId"]
                    .as_str()
                    .is_some_and(|id| id.starts_with("vpc-")),
                "setup: the querier must be attached to a VPC, got {configuration}"
            );
            return;
        }
        assert!(
            Instant::now() < giving_up_at,
            "setup: Lambda must report {FUNCTION:?} Active, it still reports {configuration}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// The DNS Firewall this suite builds, as the service minted it.
struct Firewall {
    /// `FirewallRuleGroup$Id`.
    group: String,
    /// The domain list the ADMITTED rule at the contested priority matches against.
    held_list: String,
    /// The domain list the REFUSED rule at that same priority was to have matched against.
    lost_list: String,
    /// The domain list a rule still matches against, whose delete is therefore refused.
    kept_list: String,
    /// The domain list the `ALERT` rule matches against.
    alerted_list: String,
}

/// Create one domain list holding `domains`, and answer the id the service minted for it.
async fn domain_list(router: &MultiServiceRouter, name: &str, domains: &[&str]) -> String {
    let created = resolver_ok(
        router,
        "CreateFirewallDomainList",
        &json!({ "CreatorRequestId": format!("{STACK}-{name}"), "Name": name }),
    )
    .await;
    let id = string_of(
        created.get("FirewallDomainList").unwrap_or_else(|| {
            panic!("setup: the create must answer a FirewallDomainList, got {created}")
        }),
        "Id",
    );
    resolver_ok(
        router,
        "UpdateFirewallDomains",
        &json!({ "FirewallDomainListId": id, "Operation": "ADD", "Domains": domains }),
    )
    .await;
    id
}

/// Create the rule group, its three domain lists and the three rules the service ADMITS, and
/// associate the group with the VPC.
async fn plant_the_firewall(router: &MultiServiceRouter, vpc: &str) -> Firewall {
    let created = resolver_ok(
        router,
        "CreateFirewallRuleGroup",
        &json!({ "CreatorRequestId": format!("{STACK}-group"), "Name": "refusals" }),
    )
    .await;
    let group = string_of(
        created.get("FirewallRuleGroup").unwrap_or_else(|| {
            panic!("setup: the create must answer a FirewallRuleGroup, got {created}")
        }),
        "Id",
    );
    let held_list = domain_list(router, "held", &[HELD_NAME]).await;
    let lost_list = domain_list(router, "lost", &[LOST_NAME]).await;
    let kept_list = domain_list(router, "kept", &[KEPT_NAME]).await;
    let alerted_list = domain_list(router, "alerted", &[ALERTED_NAME]).await;

    // The rule that WINS the contested priority, by being the first one asked for at it.
    resolver_ok(
        router,
        "CreateFirewallRule",
        &json!({
            "CreatorRequestId": format!("{STACK}-held-rule"),
            "FirewallRuleGroupId": group,
            "FirewallDomainListId": held_list,
            "Name": "held",
            "Priority": CONTESTED_PRIORITY,
            "Action": "BLOCK",
            "BlockResponse": "NXDOMAIN",
        }),
    )
    .await;
    // A rule at a priority no rule of the group holds, blocking its own way: the control that
    // shows the refusal below is about the priority and not about the create.
    resolver_ok(
        router,
        "CreateFirewallRule",
        &json!({
            "CreatorRequestId": format!("{STACK}-kept-rule"),
            "FirewallRuleGroupId": group,
            "FirewallDomainListId": kept_list,
            "Name": "kept",
            "Priority": KEPT_PRIORITY,
            "Action": "BLOCK",
            "BlockResponse": "NODATA",
        }),
    )
    .await;
    // A rule that matches without blocking, so an admitted rule that changes no answer stands
    // beside the ones that do.
    resolver_ok(
        router,
        "CreateFirewallRule",
        &json!({
            "CreatorRequestId": format!("{STACK}-alerted-rule"),
            "FirewallRuleGroupId": group,
            "FirewallDomainListId": alerted_list,
            "Name": "alerted",
            "Priority": ALERTED_PRIORITY,
            "Action": "ALERT",
        }),
    )
    .await;
    resolver_ok(
        router,
        "AssociateFirewallRuleGroup",
        &json!({
            "CreatorRequestId": format!("{STACK}-association"),
            "FirewallRuleGroupId": group,
            "VpcId": vpc,
            "Priority": ASSOCIATION_PRIORITY,
            "Name": "refusals-association",
        }),
    )
    .await;

    Firewall {
        group,
        held_list,
        lost_list,
        kept_list,
        alerted_list,
    }
}

/// Wait until everything the answer is composed from reports its terminal status: the rule group,
/// each of its rules, each domain list the rows rest on, and the association that brings the
/// group to the VPC. A list that has not settled yet is in a transition of its own, which is a
/// different refusal from the one the rows are about.
async fn wait_until_settled(router: &MultiServiceRouter, vpc: &str, firewall: &Firewall) {
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let group = resolver_ok(
            router,
            "GetFirewallRuleGroup",
            &json!({ "FirewallRuleGroupId": firewall.group }),
        )
        .await;
        let rules = resolver_ok(
            router,
            "ListFirewallRules",
            &json!({ "FirewallRuleGroupId": firewall.group }),
        )
        .await;
        let associations = resolver_ok(
            router,
            "ListFirewallRuleGroupAssociations",
            &json!({ "VpcId": vpc }),
        )
        .await;
        let mut lists_settled = true;
        for list in [
            &firewall.held_list,
            &firewall.lost_list,
            &firewall.kept_list,
            &firewall.alerted_list,
        ] {
            let read = resolver_ok(
                router,
                "GetFirewallDomainList",
                &json!({ "FirewallDomainListId": list }),
            )
            .await;
            lists_settled &= read.pointer("/FirewallDomainList/Status").and_then(Value::as_str)
                == Some(COMPLETE);
        }
        let group_settled = group
            .pointer("/FirewallRuleGroup/Status")
            .and_then(Value::as_str)
            == Some(COMPLETE);
        let rules_settled = rules
            .get("FirewallRules")
            .and_then(Value::as_array)
            .is_some_and(|listed| {
                listed.len() == 3
                    // `ListFirewallRules` reports a rule's lifecycle `Status` only while the
                    // rule has one in flight, so a rule that reports none has settled.
                    && listed.iter().all(|rule| {
                        rule.get("Status")
                            .and_then(Value::as_str)
                            .is_none_or(|status| status == COMPLETE)
                    })
            });
        let association_settled = associations
            .get("FirewallRuleGroupAssociations")
            .and_then(Value::as_array)
            .is_some_and(|listed| {
                listed
                    .iter()
                    .any(|association| association["Status"].as_str() == Some(COMPLETE))
            });
        if group_settled && rules_settled && association_settled && lists_settled {
            return;
        }
        let last = json!({ "group": group, "rules": rules, "associations": associations });
        assert!(
            Instant::now() < giving_up_at,
            "setup: the firewall must settle, it still reports {last}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// One row of the table: a query, and what the resolver must answer it before any firewall object
/// exists and while the ADMITTED rules decide. The third phase — after both refusals have been
/// answered — expects the same as the second: that is the whole point of a refused change.
struct Row {
    case: &'static str,
    /// The name the query asks about.
    name: &'static str,
    /// The record type it asks for, as RFC 1035 numbers one.
    qtype: u64,
    /// The response code and the `(type, value)` of each record the answer section carries while
    /// no rule group reaches the VPC.
    unfiltered: (u64, Vec<(u64, String)>),
    /// The same, while the admitted rules decide.
    filtered: (u64, Vec<(u64, String)>),
}

/// One `A` record holding `address`, as the querier reads one.
fn address_record(address: &str) -> Vec<(u64, String)> {
    vec![(TYPE_A, address.to_string())]
}

/// The rows: one per form the rule generalises over — a name only the public namespace answers, a
/// name of the zone no rule covers, the name the admitted rule at the contested priority blocks
/// (asked for a type the zone holds a record of and for one it does not), the name the refused
/// rule named, the name the undeletable list covers, and a name a matched `ALERT` rule leaves
/// alone.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a public name a DNS standard fixes, under no zone of the VPC",
            name: DOCUMENTATION_DOMAIN,
            qtype: TYPE_A,
            unfiltered: (RCODE_NOERROR, address_record(DOCUMENTATION_ADDRESS)),
            filtered: (RCODE_NOERROR, address_record(DOCUMENTATION_ADDRESS)),
        },
        Row {
            case: "a name of the VPC's private zone no rule of the group covers",
            name: CONTROL_NAME,
            qtype: TYPE_A,
            unfiltered: (RCODE_NOERROR, address_record(CONTROL_ADDRESS)),
            filtered: (RCODE_NOERROR, address_record(CONTROL_ADDRESS)),
        },
        Row {
            case: "the name the rule admitted at the contested priority blocks",
            name: HELD_NAME,
            qtype: TYPE_A,
            unfiltered: (RCODE_NOERROR, address_record(HELD_ADDRESS)),
            filtered: (RCODE_NXDOMAIN, Vec::new()),
        },
        Row {
            case: "that same name asked for a type its zone holds no record of",
            name: HELD_NAME,
            qtype: TYPE_AAAA,
            // The zone is authoritative for the name, which holds no record of this type.
            unfiltered: (RCODE_NOERROR, Vec::new()),
            // The rule names no Qtype, so it decides every type asked about the name.
            filtered: (RCODE_NXDOMAIN, Vec::new()),
        },
        Row {
            case: "the name the rule refused at that priority was to have blocked",
            name: LOST_NAME,
            qtype: TYPE_A,
            unfiltered: (RCODE_NOERROR, address_record(LOST_ADDRESS)),
            filtered: (RCODE_NOERROR, address_record(LOST_ADDRESS)),
        },
        Row {
            case: "the name the domain list that could not be deleted covers",
            name: KEPT_NAME,
            qtype: TYPE_A,
            unfiltered: (RCODE_NOERROR, address_record(KEPT_ADDRESS)),
            // Its rule answers NODATA: a successful answer carrying no record.
            filtered: (RCODE_NOERROR, Vec::new()),
        },
        Row {
            case: "the name a matched ALERT rule leaves to the zone",
            name: ALERTED_NAME,
            qtype: TYPE_A,
            unfiltered: (RCODE_NOERROR, address_record(ALERTED_ADDRESS)),
            filtered: (RCODE_NOERROR, address_record(ALERTED_ADDRESS)),
        },
    ]
}

/// Invoke the querier once, asking every row's query of the VPC's own resolver from inside the
/// VPC, and answer the replies it read back.
async fn probed(estate: &Estate, phase: &str, rows: &[Row]) -> Vec<Value> {
    let probes: Vec<Value> = rows
        .iter()
        .map(|row| json!({ "name": row.name, "type": row.qtype }))
        .collect();
    let event = json!({ "resolver": RANGE_RESOLVER, "probes": probes });
    let (status, headers, payload) = lambda(
        &estate.router,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/invocations"),
        Some(&event),
    )
    .await;
    assert_eq!(
        status, 200,
        "phase {phase:?}: the invocation must be served, got {status} with {payload}"
    );
    assert_eq!(
        headers
            .get("x-amz-function-error")
            .and_then(|value| value.to_str().ok()),
        None,
        "phase {phase:?}: the in-VPC querier must run to completion, got {payload}"
    );
    let results = payload
        .get("results")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| {
            panic!("phase {phase:?}: the querier must report one result per probe, got {payload}")
        });
    assert_eq!(
        results.len(),
        rows.len(),
        "phase {phase:?}: expected one result per probe, got {results:?}"
    );
    results
}

/// Hold every row's reply to what the phase expects: the response code, the records of the answer
/// section, the count the header states, and the address the reply came from.
fn assert_answers(
    phase: &str,
    rows: &[Row],
    results: &[Value],
    expected: impl Fn(&Row) -> (u64, Vec<(u64, String)>),
) {
    for (row, result) in rows.iter().zip(results) {
        let (code, records) = expected(row);
        let case = row.case;
        let (name, qtype) = (row.name, row.qtype);
        assert_eq!(
            result.get("rcode").and_then(Value::as_u64),
            Some(code),
            "phase {phase:?}, case {case:?}: expected response code {code} for {name} ({qtype}), \
             got {result}"
        );
        let held = result
            .get("records")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let reported: Vec<(u64, String)> = held
            .iter()
            .map(|record| {
                (
                    record
                        .get("type")
                        .and_then(Value::as_u64)
                        .unwrap_or_default(),
                    record
                        .get("value")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                )
            })
            .collect();
        assert_eq!(
            reported, records,
            "phase {phase:?}, case {case:?}: expected the records {records:?} for {name} \
             ({qtype}), got {result}"
        );
        assert_eq!(
            result.get("ancount").and_then(Value::as_u64),
            Some(records.len() as u64),
            "phase {phase:?}, case {case:?}: expected the answer count to agree with the \
             records, got {result}"
        );
        // The reply came back from the address the query was sent to, as a datagram's answer does.
        assert_eq!(
            result
                .get("peer")
                .and_then(Value::as_array)
                .and_then(|peer| peer.first())
                .and_then(Value::as_str),
            Some(RANGE_RESOLVER),
            "phase {phase:?}, case {case:?}: expected the reply to come from {RANGE_RESOLVER}, \
             got {result}"
        );
    }
}

/// Ask for a second rule at a priority the group already holds, and hold the service to refusing
/// it without writing anything: the rules the group reports are the ones it held before.
async fn the_contested_priority_is_refused(estate: &Estate, firewall: &Firewall) {
    let case = "a second rule at a priority the group already holds";
    let before = resolver_ok(
        &estate.router,
        "ListFirewallRules",
        &json!({ "FirewallRuleGroupId": firewall.group }),
    )
    .await;
    let (status, refusal) = resolver(
        &estate.router,
        "CreateFirewallRule",
        &json!({
            "CreatorRequestId": format!("{STACK}-lost-rule"),
            "FirewallRuleGroupId": firewall.group,
            "FirewallDomainListId": firewall.lost_list,
            "Name": "lost",
            "Priority": CONTESTED_PRIORITY,
            "Action": "BLOCK",
            "BlockResponse": "NXDOMAIN",
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: the create must be refused with HTTP 400, got {status} with {refusal}"
    );
    assert!(
        refusal["__type"]
            .as_str()
            .is_some_and(|kind| kind.contains("ValidationException")),
        "case {case:?}: the create must be refused ValidationException, got {refusal}"
    );
    let message = refusal["Message"].as_str().unwrap_or_default();
    assert!(
        message.contains(CODE_PRIORITY_IN_USE) && message.contains(&firewall.group),
        "case {case:?}: expected the refusal to carry {CODE_PRIORITY_IN_USE} and name the rule \
         group {}, got {message:?}",
        firewall.group
    );
    let after = resolver_ok(
        &estate.router,
        "ListFirewallRules",
        &json!({ "FirewallRuleGroupId": firewall.group }),
    )
    .await;
    assert_eq!(
        after, before,
        "case {case:?}: a refused create must leave the group's rules exactly as they were, got \
         {after}"
    );
}

/// Ask for the delete of a domain list a rule still matches against, and hold the service to
/// refusing it without writing anything: the list is still there, holding what it held.
async fn the_in_use_domain_list_delete_is_refused(estate: &Estate, firewall: &Firewall) {
    let case = "the delete of a domain list a rule still matches against";
    let (status, refusal) = resolver(
        &estate.router,
        "DeleteFirewallDomainList",
        &json!({ "FirewallDomainListId": firewall.kept_list }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: the delete must be refused with HTTP 400, got {status} with {refusal}"
    );
    assert!(
        refusal["__type"]
            .as_str()
            .is_some_and(|kind| kind.contains("ConflictException")),
        "case {case:?}: the delete must be refused ConflictException, got {refusal}"
    );
    let message = refusal["Message"].as_str().unwrap_or_default();
    assert!(
        message.contains(CODE_DOMAIN_LIST_IN_USE) && message.contains(&firewall.group),
        "case {case:?}: expected the refusal to carry {CODE_DOMAIN_LIST_IN_USE} and name the rule \
         group of the rule that holds the list, got {message:?}"
    );
    let read = resolver_ok(
        &estate.router,
        "GetFirewallDomainList",
        &json!({ "FirewallDomainListId": firewall.kept_list }),
    )
    .await;
    assert_eq!(
        read.pointer("/FirewallDomainList/Id").and_then(Value::as_str),
        Some(firewall.kept_list.as_str()),
        "case {case:?}: the refused delete must leave the list in place, got {read}"
    );
    let domains = resolver_ok(
        &estate.router,
        "ListFirewallDomains",
        &json!({ "FirewallDomainListId": firewall.kept_list }),
    )
    .await;
    let held: Vec<String> = domains["Domains"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| entry.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    // A domain list holds every name in one spelling, rooted, so that is the spelling it reports.
    assert_eq!(
        held,
        vec![format!("{KEPT_NAME}.")],
        "case {case:?}: the refused delete must leave the list holding what it held, got {domains}"
    );
}

/// RULE: the answer the Amazon-provided resolver of a VPC gives a query asked inside that VPC is
/// composed only of what the service ADMITTED for that VPC — the firewall rules of the groups
/// associated with it, then the private hosted zones associated with it, then what the public
/// namespace fixes — so a refused `CreateFirewallRule` or `DeleteFirewallDomainList` changes no
/// answer at all.
#[tokio::test]
async fn a_refused_firewall_change_leaves_the_in_vpc_answer_as_the_admitted_rules_decide_it() {
    let estate = estate().await;
    let rows = rows();

    // Before any firewall object exists: the zone answers its own names, and the public name a
    // standard fixes is answered out of that standard.
    let before = probed(&estate, "before any firewall object exists", &rows).await;
    assert_answers(
        "before any firewall object exists",
        &rows,
        &before,
        |row| row.unfiltered.clone(),
    );

    // The rules the service admits, and the association that brings them to the VPC.
    let firewall = plant_the_firewall(&estate.router, &estate.vpc).await;
    wait_until_settled(&estate.router, &estate.vpc, &firewall).await;
    let filtered = probed(&estate, "while the admitted rules decide", &rows).await;
    assert_answers(
        "while the admitted rules decide",
        &rows,
        &filtered,
        |row| row.filtered.clone(),
    );

    // The two edits the service refuses, each leaving its records exactly as they were.
    the_contested_priority_is_refused(&estate, &firewall).await;
    the_in_use_domain_list_delete_is_refused(&estate, &firewall).await;

    // And therefore the same answers: a refused change decides nothing.
    let after = probed(&estate, "after both refusals have been answered", &rows).await;
    assert_answers(
        "after both refusals have been answered",
        &rows,
        &after,
        |row| row.filtered.clone(),
    );
}
