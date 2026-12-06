// SPDX-License-Identifier: CC0-1.0

//! The ASSEMBLED emulator carries a CloudFormation stack whose resources are the AWS Client VPN
//! endpoint FAMILY of Amazon EC2 — an `AWS::EC2::VPC`, the `AWS::EC2::ClientVpnEndpoint` placed
//! in it, and the `AWS::EC2::ClientVpnAuthorizationRule` that grants ingress on that endpoint —
//! through every phase of its life: the create, the read-back, an update that DROPS the rule, and
//! the teardown.
//!
//! The rule under test: **every stack operation settles at a TERMINAL stack status, reached only
//! once each resource the operation acts on has reached its own terminal state in the service that
//! owns it — so the stack's `Outputs` read the identifiers that service minted, a resource dropped
//! from the template is taken off in that service while the resources that stay keep serving, and
//! a stack that finished deleting has released every resource, each of which the owning service
//! then refuses to report with its own not-found code and message.** Three crates have to agree
//! for that to hold (CloudFormation drives the phases and makes the calls, Amazon EC2 owns the VPC,
//! the endpoint and the rule, and Certificate Manager holds the certificates the endpoint
//! presents), so the suite lives here.
//!
//! `cloudformation_client_vpn_endpoint_family.rs` pins the create and the endpoint's reported
//! configuration over the axes the DECLARATION varies along; this suite pins the LIFECYCLE the
//! defect it was filed for never got through — the create settling, the rule-dropping update
//! settling, and the delete settling with the endpoint released before the VPC it sits in. The
//! rows differ along what the rule generalises over: the size of the client address range, the
//! transport protocol and port, whether the ingress is granted to every client or to one group,
//! whether a description is declared, and the VPC the endpoint is placed in.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_cloudformation_cloudformation::state::template::COMPOSITE_IDENTITY_SEPARATOR;
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{
    block_of, element, elements, form_encode, opt_element, outputs_of, unescape,
};

/// The region every request here is signed for, and so the region the stack's resources belong
/// to.
const REGION: &str = "us-east-1";

/// How long the suite is willing to wait for one stack phase to settle, and how often it looks
/// again. Generous, and it waits for the CONDITION — the stack resting in a status that is not in
/// progress — rather than for a fixed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(50);

/// The three resource types the stack declares.
const VPC_TYPE: &str = "AWS::EC2::VPC";
const ENDPOINT_TYPE: &str = "AWS::EC2::ClientVpnEndpoint";
const RULE_TYPE: &str = "AWS::EC2::ClientVpnAuthorizationRule";

/// The terminal stack statuses each phase of the round trip has to reach.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";

/// The `ClientVpnAuthenticationType` of the mutual-authentication option, the one that names a
/// client root certificate chain (`smithy_query(query="shape",shape="ClientVpnAuthenticationType")`).
const CERTIFICATE_AUTHENTICATION: &str = "certificate-authentication";

/// "The Client VPN endpoint has been created but no target networks have been associated" — the
/// `ClientVpnEndpointStatusCode` an endpoint with no target network association rests in
/// (`smithy_query(query="shape",shape="ClientVpnEndpointStatusCode")`).
const PENDING_ASSOCIATE: &str = "pending-associate";

/// The id prefixes Amazon EC2 mints each resource with, which is what each type's `Ref` returns.
const ENDPOINT_ID_PREFIX: &str = "cvpn-endpoint-";
const VPC_ID_PREFIX: &str = "vpc-";

/// The error code and message Amazon EC2 answers a Client VPN endpoint it holds none of with, and
/// the pair it answers an absent VPC with. Everything outside the identifier is FIXED text; the
/// identifier is the one the request named.
const ENDPOINT_NOT_FOUND_CODE: &str = "InvalidClientVpnEndpointId.NotFound";
const VPC_NOT_FOUND_CODE: &str = "InvalidVpcID.NotFound";

/// The tag key each row's resources are marked with, so the describe can be narrowed to the row's
/// own endpoint through the tag filter family Amazon EC2 answers.
const RUN_TAG: &str = "run";

/// The emulator with the three services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_acm_certificatemanager::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes the
/// request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one action over a query-protocol wire of `service`, with `version` as that service's own
/// API version.
async fn query(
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

/// Call one CloudFormation action over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    query(router, "cloudformation", "2010-05-15", action, members).await
}

/// Call one Amazon EC2 action over its own ec2Query wire — the service that OWNS all three types,
/// asked directly so what the stack claims is checked against that service's own answer.
async fn ec2(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    query(router, "ec2", "2016-11-15", action, members).await
}

/// One certificate created through Certificate Manager's OWN `RequestCertificate`, answering the
/// ARN that service minted for it — so the endpoint presents a certificate the owning service
/// really holds rather than one this suite made up.
async fn certificate(router: &MultiServiceRouter, case: &str, domain: &str) -> String {
    let body = json!({ "DomainName": domain, "ValidationMethod": "DNS" }).to_string();
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("acm.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", "CertificateManager.RequestCertificate")
        .header("authorization", authorization("acm"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from RequestCertificate, got {status} with {answered}"
    );
    answered["CertificateArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no CertificateArn in {answered}"))
        .to_string()
}

/// The `DescribeStacks` body once the stack rests in a status that is not in progress, or the last
/// one read when the deadline passes. The stack is addressed by the id `CreateStack` answered, the
/// only name a stack keeps through its own deletion.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack_id: &str) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack_id)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body {body}"
        );
        let settled = opt_element(&body, "StackStatus")
            .is_some_and(|stack_status| !stack_status.ends_with("_IN_PROGRESS"));
        if settled || Instant::now() >= deadline {
            return body;
        }
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// The status the stack settled in, asserted to be `expected`, with the stack's own events quoted
/// when it is not: that is where the per-resource failure reason lives.
async fn settles_in(
    router: &MultiServiceRouter,
    case: &str,
    phase: &str,
    stack_id: &str,
    expected: &str,
) -> String {
    let body = settled_stack(router, case, stack_id).await;
    let reported = opt_element(&body, "StackStatus");
    if reported.as_deref() != Some(expected) {
        let (_, events) =
            cloudformation(router, "DescribeStackEvents", &[("StackName", stack_id)]).await;
        panic!(
            "case {case:?}: expected the {phase} to settle in {expected}, got {reported:?} in \
             {body} with the events {events}"
        );
    }
    body
}

/// The `Outputs` of a settled stack, as the key-to-value map a client reads them as.
fn published(body: &str, case: &str, key: &str) -> String {
    outputs_of(body)
        .get(key)
        .unwrap_or_else(|| panic!("case {case:?}: no {key} output in {body}"))
        .clone()
}

/// What Amazon EC2 answers for the ONE endpoint carrying this row's run tag: the describe narrowed
/// by the tag filter family that service answers for a Client VPN endpoint
/// (`DescribeClientVpnEndpoints`' own `tag:<key>` filter).
async fn endpoints_tagged(router: &MultiServiceRouter, run: &str) -> (u16, String) {
    ec2(
        router,
        "DescribeClientVpnEndpoints",
        &[
            ("Filter.1.Name", &format!("tag:{RUN_TAG}")),
            ("Filter.1.Value.1", run),
        ],
    )
    .await
}

/// What that service answers for `endpoint_id` by id — a refusal once the account holds no such
/// endpoint.
async fn endpoint_by_id(router: &MultiServiceRouter, endpoint_id: &str) -> (u16, String) {
    ec2(
        router,
        "DescribeClientVpnEndpoints",
        &[("ClientVpnEndpointId.1", endpoint_id)],
    )
    .await
}

/// What it answers for `vpc_id` — a refusal once the account holds no such VPC.
async fn vpc_by_id(router: &MultiServiceRouter, vpc_id: &str) -> (u16, String) {
    ec2(router, "DescribeVpcs", &[("VpcId.1", vpc_id)]).await
}

/// The networks Amazon EC2 reports authorization rules for on `endpoint_id`, sorted.
async fn authorized_networks(
    router: &MultiServiceRouter,
    case: &str,
    endpoint_id: &str,
) -> Vec<String> {
    let (status, body) = ec2(
        router,
        "DescribeClientVpnAuthorizationRules",
        &[("ClientVpnEndpointId", endpoint_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeClientVpnAuthorizationRules, got {status} \
         with body {body}"
    );
    let mut networks = elements(&body, "destinationCidr");
    networks.sort();
    networks
}

/// One row of the round-trip table.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    /// The block of the `AWS::EC2::VPC` the endpoint is placed in, by `Ref`.
    vpc_cidr_block: &'static str,
    /// "Client CIDR range must have a size of at least /22 and must not be greater than /12"
    /// (`CreateClientVpnEndpointRequest$ClientCidrBlock`) — the rows span both published bounds
    /// and a size between them.
    client_cidr_block: &'static str,
    transport_protocol: Option<&'static str>,
    vpn_port: Option<&'static str>,
    description: Option<&'static str>,
    /// The network the rule grants, and the group it grants it to — `None` for the rule that
    /// grants every client access.
    network: &'static str,
    group: Option<&'static str>,
}

/// The round trips the rule is written against. They differ along the client range's size (the
/// longest published prefix, one between the bounds, and the shortest), the transport protocol and
/// port, whether a description is declared, the VPC the endpoint is placed in, and whether the
/// ingress is granted to one group or to every client.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the smallest published client range, granted to every client",
            stack_name: "client-vpn-round-trip-all-groups",
            vpc_cidr_block: "10.96.0.0/16",
            client_cidr_block: "10.199.0.0/22",
            transport_protocol: None,
            vpn_port: None,
            description: Some("the remote access endpoint"),
            network: "10.96.1.0/24",
            group: None,
        },
        Row {
            case: "a range between the bounds over TCP on the other published port, one group",
            stack_name: "client-vpn-round-trip-one-group",
            vpc_cidr_block: "172.31.0.0/16",
            client_cidr_block: "192.168.0.0/16",
            transport_protocol: Some("tcp"),
            vpn_port: Some("1194"),
            description: None,
            network: "172.31.5.0/24",
            group: Some("S-1-5-21-1004336348-1177238915-682003330-512"),
        },
        Row {
            case: "the largest published client range, granted to one group",
            stack_name: "client-vpn-round-trip-largest-range",
            vpc_cidr_block: "192.168.0.0/16",
            client_cidr_block: "10.0.0.0/12",
            transport_protocol: Some("udp"),
            vpn_port: Some("443"),
            description: Some("the whole estate"),
            network: "192.168.4.0/24",
            group: Some("engineering"),
        },
    ]
}

/// The template one row deploys. `keep_rule` is false for the UPDATE, which drops the
/// authorization rule and the output that read its `Ref` while leaving the VPC and the endpoint
/// exactly as declared.
fn template(row: &Row, server: &str, client: &str, keep_rule: bool) -> String {
    let mut endpoint = json!({
        "ClientCidrBlock": row.client_cidr_block,
        "ServerCertificateArn": server,
        "AuthenticationOptions": [{
            "Type": CERTIFICATE_AUTHENTICATION,
            "MutualAuthentication": {"ClientRootCertificateChainArn": client},
        }],
        "ConnectionLogOptions": {"Enabled": false},
        "VpcId": {"Ref": "Vpc"},
        "TagSpecifications": [{
            "ResourceType": "client-vpn-endpoint",
            "Tags": [{"Key": RUN_TAG, "Value": row.stack_name}],
        }],
    });
    if let Some(protocol) = row.transport_protocol {
        endpoint["TransportProtocol"] = json!(protocol);
    }
    if let Some(port) = row.vpn_port {
        endpoint["VpnPort"] = json!(port);
    }
    if let Some(description) = row.description {
        endpoint["Description"] = json!(description);
    }

    let mut resources = json!({
        "Vpc": {"Type": VPC_TYPE, "Properties": {"CidrBlock": row.vpc_cidr_block}},
        "Endpoint": {"Type": ENDPOINT_TYPE, "Properties": endpoint},
    });
    let mut outputs = json!({
        "VpcRef": {"Value": {"Ref": "Vpc"}},
        "EndpointRef": {"Value": {"Ref": "Endpoint"}},
    });
    if keep_rule {
        let mut rule = json!({
            "ClientVpnEndpointId": {"Ref": "Endpoint"},
            "TargetNetworkCidr": row.network,
            "Description": "the authorized network",
        });
        match row.group {
            Some(group) => rule["AccessGroupId"] = json!(group),
            None => rule["AuthorizeAllGroups"] = json!(true),
        }
        resources["Rule"] = json!({"Type": RULE_TYPE, "Properties": rule});
        outputs["RuleRef"] = json!({"Value": {"Ref": "Rule"}});
    }

    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": resources,
        "Outputs": outputs,
    })
    .to_string()
}

/// The round trip: the create settles in `CREATE_COMPLETE` publishing the identifiers Amazon EC2
/// minted, the endpoint reads back on that service's own describe with the configuration the
/// template declared and the status an endpoint with no target network rests in, an update that
/// drops the authorization rule settles in `UPDATE_COMPLETE` with the rule gone from the still
/// live endpoint, and the delete settles in `DELETE_COMPLETE` with the endpoint released before
/// the VPC it sat in — after which that service refuses to report either, each with its own code
/// and message.
#[tokio::test]
async fn a_client_vpn_endpoint_family_stack_settles_through_every_phase() {
    for row in rows() {
        let case = row.case;
        let router = build_router();
        let server = certificate(&router, case, "vpn.example.com").await;
        let client = certificate(&router, case, "clients.example.com").await;

        // ---- create ----------------------------------------------------------------------
        let (status, created) = cloudformation(
            &router,
            "CreateStack",
            &[
                ("StackName", row.stack_name),
                ("TemplateBody", &template(&row, &server, &client, true)),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {created}"
        );
        let stack_id = element(&created, "StackId");

        let settled = settles_in(&router, case, "create", &stack_id, CREATE_COMPLETE).await;
        let vpc_id = published(&settled, case, "VpcRef");
        let endpoint_id = published(&settled, case, "EndpointRef");
        assert!(
            vpc_id.starts_with(VPC_ID_PREFIX),
            "case {case:?}: expected the id Amazon EC2 mints a VPC with, got {vpc_id:?}"
        );
        assert!(
            endpoint_id.starts_with(ENDPOINT_ID_PREFIX),
            "case {case:?}: expected the id Amazon EC2 mints a Client VPN endpoint with, got \
             {endpoint_id:?}"
        );
        // An authorization rule's `Ref` is the encoded triple that names one rule: the endpoint,
        // the network it grants and the group it grants it to — the group's field empty for the
        // rule granted to every client. The separator is read from the service that joins
        // composite ids with it, so this expectation cannot drift from it.
        let encoded_triple = aws_smithy_types::base64::encode(format!(
            "{endpoint_id}{separator}{network}{separator}{group}",
            separator = COMPOSITE_IDENTITY_SEPARATOR,
            network = row.network,
            group = row.group.unwrap_or_default()
        ));
        assert_eq!(
            published(&settled, case, "RuleRef"),
            encoded_triple,
            "case {case:?}: an authorization rule's Ref is the encoded triple naming it, in \
             {settled}"
        );

        // ---- the read-back, against the owning service's own reports ----------------------
        let (status, vpc) = vpc_by_id(&router, &vpc_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected Amazon EC2 to report the VPC the stack published, got \
             {status} with body {vpc}"
        );
        assert_eq!(
            elements(&vpc, "cidrBlock").first().map(String::as_str),
            Some(row.vpc_cidr_block),
            "case {case:?}: expected the block the template declared, got {vpc}"
        );

        let (status, reported) = endpoints_tagged(&router, row.stack_name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from the tag-filtered describe, got {status} with \
             body {reported}"
        );
        assert_eq!(
            elements(&reported, "clientVpnEndpointId"),
            vec![endpoint_id.clone()],
            "case {case:?}: expected the run's tag to select exactly the endpoint the stack \
             published, got {reported}"
        );
        assert_eq!(
            elements(&reported, "vpcId"),
            vec![vpc_id.clone()],
            "case {case:?}: expected the endpoint to sit in the stack's own VPC, got {reported}"
        );
        assert_eq!(
            elements(&reported, "clientCidrBlock"),
            vec![row.client_cidr_block.to_string()],
            "case {case:?}: expected the client range the template declared, got {reported}"
        );
        assert_eq!(
            elements(&reported, "transportProtocol"),
            vec![row.transport_protocol.unwrap_or("udp").to_string()],
            "case {case:?}: expected the transport protocol in force, got {reported}"
        );
        assert_eq!(
            elements(&reported, "vpnPort"),
            vec![row.vpn_port.unwrap_or("443").to_string()],
            "case {case:?}: expected the port in force, got {reported}"
        );
        assert_eq!(
            elements(&reported, "serverCertificateArn"),
            vec![server.clone()],
            "case {case:?}: expected the certificate Certificate Manager holds, got {reported}"
        );
        // The endpoint has no target network associated, so it rests in the status an endpoint in
        // that position holds.
        assert_eq!(
            block_of(&reported, "status").map(|status| element(status, "code")),
            Some(PENDING_ASSOCIATE.to_string()),
            "case {case:?}: expected the status an endpoint with no target network rests in, got \
             {reported}"
        );
        let logging = block_of(&reported, "connectionLogOptions")
            .unwrap_or_else(|| panic!("case {case:?}: no connectionLogOptions in {reported}"));
        // `ConnectionLogResponseOptions`' own members carry no `ec2QueryName` of their own
        // (`smithy_query(query="shape",shape="ConnectionLogResponseOptions")`), so they are
        // spelled on the wire as the model names them — unlike the members around them.
        assert_eq!(
            element(logging, "Enabled"),
            "false",
            "case {case:?}: expected the logging the template declared, got {reported}"
        );
        assert_eq!(
            element(logging, "IncludeAuthorizationPolicyContext"),
            "false",
            "case {case:?}: expected no authorization policy context in the logs, got {reported}"
        );
        let authentication = block_of(&reported, "authenticationOptions")
            .unwrap_or_else(|| panic!("case {case:?}: no authenticationOptions in {reported}"));
        assert_eq!(
            elements(authentication, "type"),
            vec![CERTIFICATE_AUTHENTICATION.to_string()],
            "case {case:?}: expected the authentication option the template declared, got \
             {reported}"
        );
        assert_eq!(
            elements(authentication, "clientRootCertificateChain"),
            vec![client.clone()],
            "case {case:?}: expected the client root chain the template named, got {reported}"
        );

        let networks = authorized_networks(&router, case, &endpoint_id).await;
        assert_eq!(
            networks,
            vec![row.network.to_string()],
            "case {case:?}: expected the network the template authorized, got {networks:?}"
        );

        // ---- the update that drops the rule ----------------------------------------------
        let (status, updated) = cloudformation(
            &router,
            "UpdateStack",
            &[
                ("StackName", &stack_id),
                ("TemplateBody", &template(&row, &server, &client, false)),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with body {updated}"
        );
        let settled = settles_in(&router, case, "update", &stack_id, UPDATE_COMPLETE).await;
        assert_eq!(
            authorized_networks(&router, case, &endpoint_id).await,
            Vec::<String>::new(),
            "case {case:?}: a rule dropped from the template is revoked on the endpoint"
        );
        // The endpoint the update KEPT is still the one EC2 holds, under the identity the stack
        // still publishes: dropping one resource takes nothing else off.
        assert_eq!(
            published(&settled, case, "EndpointRef"),
            endpoint_id,
            "case {case:?}: expected the endpoint to survive the update, got {settled}"
        );
        let (status, reported) = endpoint_by_id(&router, &endpoint_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the endpoint to still be reported after the update, got \
             {status} with body {reported}"
        );
        assert_eq!(
            block_of(&reported, "status").map(|status| element(status, "code")),
            Some(PENDING_ASSOCIATE.to_string()),
            "case {case:?}: expected the surviving endpoint to still be live, got {reported}"
        );

        // ---- the teardown -----------------------------------------------------------------
        let (status, deleted) =
            cloudformation(&router, "DeleteStack", &[("StackName", &stack_id)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {deleted}"
        );
        settles_in(&router, case, "delete", &stack_id, DELETE_COMPLETE).await;

        // A stack that finished deleting has released every resource, so the owning service
        // refuses to report each of them — with its own code, and the message it words that code
        // in, everything outside the identifier fixed text.
        let (status, refused) = endpoint_by_id(&router, &endpoint_id).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for the released endpoint, got {status} with body \
             {refused}"
        );
        assert_eq!(
            element(&refused, "Code"),
            ENDPOINT_NOT_FOUND_CODE,
            "case {case:?}: got {refused}"
        );
        assert_eq!(
            element(&refused, "Message"),
            format!("Endpoint {endpoint_id} does not exist"),
            "case {case:?}: got {refused}"
        );

        let (status, refused) = vpc_by_id(&router, &vpc_id).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for the released VPC, got {status} with body \
             {refused}"
        );
        assert_eq!(
            element(&refused, "Code"),
            VPC_NOT_FOUND_CODE,
            "case {case:?}: got {refused}"
        );
        // The identifier travels inside an XML text node, so the quotes the message words the
        // id in reach the reader escaped: the message is compared as the service WROTE it.
        assert_eq!(
            unescape(&element(&refused, "Message")),
            format!("The vpc ID '{vpc_id}' does not exist"),
            "case {case:?}: got {refused}"
        );
    }
}
