// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares an `AWS::ApiGatewayV2::VpcLink` provisions that link
//! in API Gateway v2 — and publishes the identifier that service minted for it.
//!
//! The rule under test: **a stack that reaches a completed status has created every declared
//! resource of a type this emulator serves in the service that OWNS it, and the identifier
//! CloudFormation publishes for one — what `Ref` resolves to, what `Fn::GetAtt` reads and what
//! `DescribeStackResources` reports — is the identifier that service assigned, so every read of
//! that service resolves it.** For this type the identifier is the `VpcLinkId`
//! `CreateVpcLink` answers, and the reads are `GetVpcLink` and `GetVpcLinks`: a link whose id
//! resolves to nothing is the defect this suite pins. Three crates have to agree for the rule
//! to hold (CloudFormation makes the calls, API Gateway v2 serves them, and Amazon EC2 owns the
//! subnets a link is placed in), so the suite lives here rather than in any of them.
//!
//! The rows differ along what the rule generalises over: how many subnets the link declares,
//! whether it declares security groups, whether it declares tags, and the form the template
//! publishes the identifier in (`Ref` and `Fn::GetAtt VpcLinkId`). Every expected value is
//! computed from what the row declares or read from the owning service, never from the answer
//! being checked.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_provisions_stack_resources::{outputs_of, xml_text};
use crate::query_wire::form_encode;

/// The Region every request below is signed for, and so the Region the stack's resources, the
/// subnets they are placed in and the link itself belong to.
const REGION: &str = "us-west-2";

/// The EC2 API version a client sends in an ec2Query body.
const EC2_API_VERSION: &str = "2016-11-15";

/// The status a stack that created everything it declared reports.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The status a stack whose update went through reports.
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// The `VpcLinkStatus` a link that has finished coming up reports.
const AVAILABLE: &str = "AVAILABLE";

/// How long a poll waits for a condition before giving up — generous, because what it waits
/// for is a span the services' own clocks owe rather than anything this test measures.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long one poll pauses before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// One emulator carrying the three services this suite exercises over ONE shared engine, as
/// the production router mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_apigatewayv2_apigatewayv2::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request here; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one API Gateway v2 operation over its restJson1 wire.
async fn apigatewayv2(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .map(|value| serde_json::to_vec(&value).expect("serialize the request body"))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("apigateway.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("apigateway"))
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, answered)
}

/// One ec2Query action that must succeed, answered with its XML body.
async fn ec2(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version={EC2_API_VERSION}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ec2.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("ec2"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "setup: EC2 {action} must succeed, got {status} with {text}"
    );
    text
}

/// The text of one XML element of an EC2 answer.
fn element(xml: &str, tag: &str) -> String {
    crate::query_wire::element(xml, tag)
}

/// The subnets of one VPC the account really holds: one per entry of `zones`, minted through
/// EC2's own operations, plus a security group of that VPC.
async fn network(router: &MultiServiceRouter, second_octet: u8, zones: &[&str]) -> (Vec<String>, String) {
    let cidr = format!("10.{second_octet}.0.0/16");
    let vpc = element(&ec2(router, "CreateVpc", &[("CidrBlock", &cidr)]).await, "vpcId");
    let mut subnets = Vec::new();
    for (index, zone) in zones.iter().enumerate() {
        let subnet_cidr = format!("10.{second_octet}.{}.0/24", index + 1);
        subnets.push(element(
            &ec2(
                router,
                "CreateSubnet",
                &[
                    ("VpcId", vpc.as_str()),
                    ("CidrBlock", subnet_cidr.as_str()),
                    ("AvailabilityZone", zone),
                ],
            )
            .await,
            "subnetId",
        ));
    }
    let group = element(
        &ec2(
            router,
            "CreateSecurityGroup",
            &[
                ("VpcId", vpc.as_str()),
                ("GroupName", &format!("vpclink-{second_octet}")),
                ("GroupDescription", "the security group of the link"),
            ],
        )
        .await,
        "groupId",
    );
    (subnets, group)
}

/// The template one row deploys: a single `AWS::ApiGatewayV2::VpcLink` over the properties the
/// row states, publishing its identifier under both forms the type's return values name.
fn template(properties: &Value) -> String {
    json!({
        "Resources": { "Link": { "Type": "AWS::ApiGatewayV2::VpcLink",
                                 "Properties": properties } },
        "Outputs": {
            "Referenced": { "Value": { "Ref": "Link" } },
            "Attributed": { "Value": { "Fn::GetAtt": ["Link", "VpcLinkId"] } },
        },
    })
    .to_string()
}

/// Deploy `template` as `stack_name` and answer the outputs of the completed stack.
async fn deployed(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> BTreeMap<String, String> {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[("StackName", stack_name), ("TemplateBody", template)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with {body}"
    );
    settled(router, case, stack_name, CREATE_COMPLETE).await
}

/// Poll `DescribeStacks` until the stack reports `expected`, and answer its outputs.
///
/// Waits for the CONDITION rather than for a span: the stack holds its resource's creation open
/// until API Gateway v2 reports the link available, which is a transition that service's own
/// clock owes.
async fn settled(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    expected: &str,
) -> BTreeMap<String, String> {
    let deadline = Instant::now() + POLL_DEADLINE;
    let mut last = String::new();
    while Instant::now() < deadline {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with {body}"
        );
        let reported = xml_text(&body, "StackStatus").unwrap_or_default();
        if reported == expected {
            let outputs = outputs_of(&body);
            for (key, value) in &outputs {
                assert!(
                    !value.is_empty(),
                    "case {case:?}: output {key} must carry a resolved value, got {value:?}"
                );
            }
            return outputs;
        }
        last = format!("{reported} with {body}");
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: expected the stack to reach {expected}, last saw {last}");
}

/// Poll `GetVpcLink` until the link reports [`AVAILABLE`], and answer the record it reported.
async fn available_link(router: &MultiServiceRouter, case: &str, vpc_link_id: &str) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    let mut last = String::new();
    while Instant::now() < deadline {
        let (status, body) =
            apigatewayv2(router, "GET", &format!("/v2/vpclinks/{vpc_link_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetVpcLink({vpc_link_id}) to answer 200, got {status} \
             with {body}"
        );
        if body.get("vpcLinkStatus").and_then(Value::as_str) == Some(AVAILABLE) {
            return body;
        }
        last = body.to_string();
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: expected the link to reach {AVAILABLE}, last saw {last}");
}

/// The list of strings a member of an answered document carries.
fn texts(case: &str, body: &Value, member: &str) -> Vec<String> {
    body.get(member)
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} list in {body}"))
        .iter()
        .map(|value| value.as_str().unwrap_or_default().to_string())
        .collect()
}

/// One row: what the declaration states besides the link's name.
struct Row {
    case: &'static str,
    /// How many subnets of one VPC the link is declared over, one per Availability Zone.
    zones: &'static [&'static str],
    /// Whether the declaration states the security groups of that VPC.
    security_groups: bool,
    /// The tags the declaration states, if any.
    tags: Option<Value>,
}

/// RULE: the link a stack declares is created in API Gateway v2, and the id the stack publishes
/// — through `Ref` and through `Fn::GetAtt VpcLinkId` alike — is the one that service minted,
/// so `GetVpcLink` resolves it and reports the declaration the template asked for.
#[tokio::test]
async fn a_stack_creates_the_vpc_link_it_declares_in_api_gateway_v2() {
    let rows = [
        Row {
            case: "two subnets in distinct zones",
            zones: &["us-west-2a", "us-west-2b"],
            security_groups: false,
            tags: None,
        },
        Row {
            case: "one subnet, with the VPC's security group",
            zones: &["us-west-2a"],
            security_groups: true,
            tags: None,
        },
        Row {
            case: "three subnets, security groups and tags",
            zones: &["us-west-2a", "us-west-2b", "us-west-2c"],
            security_groups: true,
            tags: Some(json!({ "team": "platform" })),
        },
    ];

    let router = build_router();
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let octet = u8::try_from(index + 1).expect("a small index");
        let (subnets, group) = network(&router, octet, row.zones).await;
        let stack_name = format!("apigwv2-vpclink-{index}");
        let name = format!("{stack_name}-link");
        let mut properties = json!({ "Name": name, "SubnetIds": subnets });
        if row.security_groups {
            properties["SecurityGroupIds"] = json!([group]);
        }
        if let Some(tags) = &row.tags {
            properties["Tags"] = tags.clone();
        }
        let outputs = deployed(&router, case, &stack_name, &template(&properties)).await;

        // Both published forms carry the SAME identifier, which is the one only API Gateway v2
        // can have produced: nothing in the declaration states it.
        let referenced = outputs
            .get("Referenced")
            .unwrap_or_else(|| panic!("case {case:?}: no Referenced output in {outputs:?}"))
            .clone();
        let attributed = outputs
            .get("Attributed")
            .unwrap_or_else(|| panic!("case {case:?}: no Attributed output in {outputs:?}"));
        assert_eq!(
            &referenced, attributed,
            "case {case:?}: expected Ref and Fn::GetAtt VpcLinkId to publish one identifier, \
             got {referenced:?} and {attributed:?}"
        );

        // The id the stack published is one the OWNING service resolves — the whole of what
        // this suite is about — and the link it reports carries the declaration.
        let reported = available_link(&router, case, &referenced).await;
        assert_eq!(
            reported.get("name").and_then(Value::as_str),
            Some(name.as_str()),
            "case {case:?}: expected GetVpcLink to report the declared name, got {reported}"
        );
        assert_eq!(
            texts(case, &reported, "subnetIds"),
            subnets,
            "case {case:?}: expected GetVpcLink to report the declared subnets, got {reported}"
        );
        let expected_groups: Vec<String> = match row.security_groups {
            true => vec![group.clone()],
            false => Vec::new(),
        };
        assert_eq!(
            texts(case, &reported, "securityGroupIds"),
            expected_groups,
            "case {case:?}: expected GetVpcLink to report the declared security groups, got \
             {reported}"
        );
        assert_eq!(
            reported.get("vpcLinkId").and_then(Value::as_str),
            Some(referenced.as_str()),
            "case {case:?}: expected the link to report the id the stack published, got \
             {reported}"
        );

        // ...and the account's own listing holds it, under the name the declaration asked for.
        let (status, listed) = apigatewayv2(&router, "GET", "/v2/vpclinks", None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetVpcLinks to answer 200, got {status} with {listed}"
        );
        let found = listed
            .get("items")
            .and_then(Value::as_array)
            .map(|items| {
                items.iter().any(|item| {
                    item.get("vpcLinkId").and_then(Value::as_str) == Some(referenced.as_str())
                        && item.get("name").and_then(Value::as_str) == Some(name.as_str())
                })
            })
            .unwrap_or_default();
        assert!(
            found,
            "case {case:?}: expected GetVpcLinks to list the link {referenced} named {name:?}, \
             got {listed}"
        );
    }
}

/// RULE: a changed declaration of the one property `UpdateVpcLink` takes — the link's name — is
/// applied to the link the stack created, under the same identifier, rather than replacing it;
/// and the stack's delete removes it from the owning service.
#[tokio::test]
async fn a_changed_name_is_applied_to_the_link_the_stack_created() {
    let case = "a renamed link";
    let router = build_router();
    let (subnets, _group) = network(&router, 9, &["us-west-2a", "us-west-2b"]).await;
    let stack_name = "apigwv2-vpclink-renamed";
    let first = format!("{stack_name}-before");
    let outputs = deployed(
        &router,
        case,
        stack_name,
        &template(&json!({ "Name": first, "SubnetIds": subnets })),
    )
    .await;
    let created = outputs
        .get("Referenced")
        .unwrap_or_else(|| panic!("case {case:?}: no Referenced output in {outputs:?}"))
        .clone();
    available_link(&router, case, &created).await;

    let renamed = format!("{stack_name}-after");
    let (status, body) = cloudformation(
        &router,
        "UpdateStack",
        &[
            ("StackName", stack_name),
            (
                "TemplateBody",
                &template(&json!({ "Name": renamed, "SubnetIds": subnets })),
            ),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with {body}"
    );
    let updated = settled(&router, case, stack_name, UPDATE_COMPLETE).await;
    assert_eq!(
        updated.get("Referenced"),
        Some(&created),
        "case {case:?}: expected the link to keep the id it was created under, got {updated:?}"
    );
    let reported = available_link(&router, case, &created).await;
    assert_eq!(
        reported.get("name").and_then(Value::as_str),
        Some(renamed.as_str()),
        "case {case:?}: expected GetVpcLink to report the renamed link, got {reported}"
    );

    // The stack's delete takes the link with it: the id it published resolves to nothing once
    // the owning service has finished removing it.
    let (status, body) = cloudformation(&router, "DeleteStack", &[("StackName", stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with {body}"
    );
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, body) =
            apigatewayv2(&router, "GET", &format!("/v2/vpclinks/{created}"), None).await;
        if status == 404 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected GetVpcLink({created}) to answer 404 once the stack was \
             deleted, last saw {status} with {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
