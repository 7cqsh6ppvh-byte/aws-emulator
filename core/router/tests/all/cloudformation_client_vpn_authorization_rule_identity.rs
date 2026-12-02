// SPDX-License-Identifier: CC0-1.0

//! The IDENTITY a CloudFormation stack publishes for an `AWS::EC2::ClientVpnAuthorizationRule`
//! — what `{"Ref": …}` resolves to, and what `DescribeStackResources` reports as that
//! resource's physical id.
//!
//! The rule under test: **a rule of a Client VPN endpoint is named by the endpoint it is on,
//! the network it grants access to and the group it grants that network to, and the physical
//! resource id a stack publishes for one is that whole triple — every field present, the
//! group's one empty where the grant names no group — joined with CloudFormation's composite
//! separator and base64-encoded.** So a client that base64-decodes the id recovers exactly
//! the three values a Client VPN call on the rule takes, an all-groups rule is told apart
//! from one scoped to a group, and two rules of one endpoint on one network for different
//! groups carry different ids.
//!
//! Three crates have to agree for that to hold (CloudFormation deploys the template and
//! publishes the identity, Amazon EC2 owns the rules the decoded id has to resolve against,
//! and Certificate Manager holds the certificates the endpoint presents), so the suite lives
//! here: a crate-local test can only see one side of it.
//!
//! The rows differ along what the rule generalises over: whether the grant names a group at
//! all, the FORM of the group it names (a directory group name, an identity-provider group
//! SID), and the network granted (a subnet-sized range, a /32 host route, the whole address
//! space) — including two rules on ONE network that differ only in the group, which is the
//! pair an id built from fewer than three fields collides on. Each row's id is then decoded
//! back and used to read the rule out of Amazon EC2's own
//! `DescribeClientVpnAuthorizationRules`, which is what makes it an identity rather than a
//! string.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{
    elements, form_encode, items_of, opt_element, outputs_of, physical_ids_of,
};

/// The region every request here is signed for.
const REGION: &str = "us-east-1";

/// How long the suite waits for the stack to settle, and how often it looks again. Generous:
/// it waits for the CONDITION (the stack's status), never for a fixed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);

/// The two resource types the template declares.
const ENDPOINT_TYPE: &str = "AWS::EC2::ClientVpnEndpoint";
const RULE_TYPE: &str = "AWS::EC2::ClientVpnAuthorizationRule";

/// The `ClientVpnAuthenticationType` that names a client root certificate chain
/// (`smithy_query(query="shape",shape="ClientVpnAuthenticationType")`).
const CERTIFICATE_AUTHENTICATION: &str = "certificate-authentication";

/// The id prefix Amazon EC2 mints a Client VPN endpoint with, which is what the endpoint
/// type's own `Ref` returns and so the first field of every rule's id.
const ENDPOINT_ID_PREFIX: &str = "cvpn-endpoint-";

/// The separator CloudFormation joins the parts of a composite physical resource id with,
/// read from the service that writes it rather than written twice.
const SEPARATOR: &str =
    service_com_amazonaws_cloudformation_cloudformation::state::template::COMPOSITE_IDENTITY_SEPARATOR;

/// The stack this suite deploys. One stack holds every row, because every rule of the table
/// is a rule of the SAME endpoint: that is what makes two of them collide when the id drops a
/// field.
const STACK_NAME: &str = "client-vpn-authorization-rule-identity";

/// The emulator with the three services this suite exercises, mounted on ONE engine exactly
/// as `core/router/src/lib.rs` mounts them.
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

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what
/// routes the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one action over a form-encoded query wire.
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

/// Call one Amazon EC2 action over its own ec2Query wire — the service that OWNS the rules a
/// decoded id has to resolve against.
async fn ec2(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    query(router, "ec2", "2016-11-15", action, members).await
}

/// One certificate created through Certificate Manager's OWN `RequestCertificate`, answering
/// the ARN that service minted for it.
async fn certificate(router: &MultiServiceRouter, domain: &str) -> String {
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
        "case \"the certificates the endpoint presents\": expected HTTP 200 from \
         RequestCertificate, got {status} with {answered}"
    );
    answered["CertificateArn"]
        .as_str()
        .unwrap_or_else(|| panic!("no CertificateArn in {answered}"))
        .to_string()
}

/// The `DescribeStacks` body once the stack rests in a status that is not in progress, or the
/// last one read when the deadline passes. Waits for the CONDITION, looking again until the
/// stack has settled.
async fn settled_stack(router: &MultiServiceRouter, stack_name: &str) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            status, 200,
            "case \"the deployed stack\": expected HTTP 200 from DescribeStacks, got {status} \
             with body {body}"
        );
        let settled = opt_element(&body, "StackStatus")
            .is_some_and(|stack_status| !stack_status.ends_with("_IN_PROGRESS"));
        if settled || Instant::now() >= deadline {
            return body;
        }
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// One row of the table: the rule's logical id in the template, the network it grants and the
/// group it grants that network to.
struct Row {
    case: &'static str,
    logical_id: &'static str,
    network: &'static str,
    /// The group the rule grants the network to — `None` for a rule declared with
    /// `AuthorizeAllGroups`, which names no group and whose id field for one is EMPTY.
    group: Option<&'static str>,
}

/// The grants the identity is written against. They differ along whether a group is named at
/// all, the form of the group named, and the network granted — with the first two rows
/// granting ONE network to all clients and to a group, the pair whose ids are equal unless the
/// group is part of the id.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a subnet-sized network granted to every client",
            logical_id: "RuleAllGroups",
            network: "10.96.1.0/24",
            group: None,
        },
        Row {
            case: "the same network granted to one directory group",
            logical_id: "RuleSameNetworkOneGroup",
            network: "10.96.1.0/24",
            group: Some("engineering"),
        },
        Row {
            case: "another network granted to an identity-provider group SID",
            logical_id: "RuleGroupSid",
            network: "192.168.0.0/24",
            group: Some("S-1-5-21-1004336348-1177238915-682003330-512"),
        },
        Row {
            case: "a single-address network granted to every client",
            logical_id: "RuleHostRoute",
            network: "172.16.4.9/32",
            group: None,
        },
        Row {
            case: "the whole address space granted to one group",
            logical_id: "RuleEverywhere",
            network: "0.0.0.0/0",
            group: Some("operations"),
        },
    ]
}

/// The output every row's `Ref` is published under.
fn output_key(row: &Row) -> String {
    format!("{logical}Ref", logical = row.logical_id)
}

/// The template the table deploys: one endpoint, one authorization rule per row referencing
/// it, and one output per rule carrying that rule's `Ref`.
fn template(server_certificate: &str, client_certificate: &str) -> String {
    let mut resources = serde_json::Map::new();
    resources.insert(
        "Endpoint".to_string(),
        json!({
            "Type": ENDPOINT_TYPE,
            "Properties": {
                "ClientCidrBlock": "10.100.0.0/22",
                "ServerCertificateArn": server_certificate,
                "AuthenticationOptions": [{
                    "Type": CERTIFICATE_AUTHENTICATION,
                    "MutualAuthentication": {
                        "ClientRootCertificateChainArn": client_certificate,
                    },
                }],
                "ConnectionLogOptions": {"Enabled": false},
            },
        }),
    );
    let mut outputs = serde_json::Map::new();
    outputs.insert(
        "EndpointRef".to_string(),
        json!({"Value": {"Ref": "Endpoint"}}),
    );
    for row in rows() {
        let mut properties = json!({
            "ClientVpnEndpointId": {"Ref": "Endpoint"},
            "TargetNetworkCidr": row.network,
        });
        match row.group {
            Some(group) => properties["AccessGroupId"] = json!(group),
            None => properties["AuthorizeAllGroups"] = json!(true),
        }
        resources.insert(
            row.logical_id.to_string(),
            json!({"Type": RULE_TYPE, "Properties": properties}),
        );
        outputs.insert(output_key(&row), json!({"Value": {"Ref": row.logical_id}}));
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": Value::Object(resources),
        "Outputs": Value::Object(outputs),
    })
    .to_string()
}

/// The three fields a rule's physical resource id decodes to, or a description of why it does
/// not decode to three.
fn decoded_triple(identity: &str) -> Result<(String, String, String), String> {
    let bytes = aws_smithy_types::base64::decode(identity)
        .map_err(|error| format!("it is not base64 ({error})"))?;
    let text = String::from_utf8(bytes).map_err(|error| format!("it is not text ({error})"))?;
    let fields: Vec<&str> = text.split(SEPARATOR).collect();
    match fields.as_slice() {
        [endpoint, network, group] => Ok((
            (*endpoint).to_string(),
            (*network).to_string(),
            (*group).to_string(),
        )),
        _ => Err(format!(
            "it decodes to {count} field(s) rather than three: {text:?}",
            count = fields.len()
        )),
    }
}

/// The rules Amazon EC2 reports for one endpoint on one network, each as the `(groupId,
/// accessAll)` pair that says who it grants the network to — read from the entry that carries
/// them, so a rule reported without a group contributes an empty group rather than shifting
/// the next rule's.
async fn reported_grants(
    router: &MultiServiceRouter,
    case: &str,
    endpoint_id: &str,
    network: &str,
) -> Vec<(String, String)> {
    let (status, body) = ec2(
        router,
        "DescribeClientVpnAuthorizationRules",
        &[
            ("ClientVpnEndpointId", endpoint_id),
            // "destination-cidr - The CIDR of the network to which the authorization rule
            // applies" (`DescribeClientVpnAuthorizationRulesRequest$Filters`).
            ("Filter.1.Name", "destination-cidr"),
            ("Filter.1.Value.1", network),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeClientVpnAuthorizationRules, got \
         {status} with body {body}"
    );
    let mut grants: Vec<(String, String)> = items_of(&body)
        .into_iter()
        .map(|item| {
            let group = elements(item, "groupId")
                .into_iter()
                .next()
                .unwrap_or_default();
            let access_all = elements(item, "accessAll")
                .into_iter()
                .next()
                .unwrap_or_default();
            (group, access_all)
        })
        .collect();
    grants.sort();
    grants
}

/// The identity table: every rule's `Ref` is the base64 of the three fields that name it, the
/// stack reports that same value as the resource's physical id, no two rules share one, and
/// decoding a rule's id recovers values Amazon EC2 really resolves to that rule.
#[tokio::test]
async fn an_authorization_rules_identity_is_the_encoded_endpoint_network_and_group() {
    let router = build_router();
    let server = certificate(&router, "vpn.example.com").await;
    let client = certificate(&router, "clients.example.com").await;
    let body = template(&server, &client);

    let (status, created) = cloudformation(
        &router,
        "CreateStack",
        &[("StackName", STACK_NAME), ("TemplateBody", &body)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the deployed stack\": expected HTTP 200 from CreateStack, got {status} with \
         body {created}"
    );

    let settled = settled_stack(&router, STACK_NAME).await;
    assert_eq!(
        opt_element(&settled, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case \"the deployed stack\": expected the create to complete, got {settled}"
    );
    let outputs = outputs_of(&settled);
    let endpoint_id = outputs
        .get("EndpointRef")
        .cloned()
        .unwrap_or_else(|| panic!("no EndpointRef output in {settled}"));
    assert!(
        endpoint_id.starts_with(ENDPOINT_ID_PREFIX),
        "case \"the deployed stack\": expected the id Amazon EC2 mints a Client VPN endpoint \
         with, got {endpoint_id:?}"
    );

    let (status, resources) = cloudformation(
        &router,
        "DescribeStackResources",
        &[("StackName", STACK_NAME)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the deployed stack\": expected HTTP 200 from DescribeStackResources, got \
         {status} with body {resources}"
    );
    let physical_ids = physical_ids_of(&resources);
    assert_eq!(
        physical_ids.get("Endpoint"),
        Some(&endpoint_id),
        "case \"the deployed stack\": expected the endpoint resource to report the id its Ref \
         published, got {resources}"
    );

    let mut seen: Vec<(String, &str)> = Vec::new();
    for row in rows() {
        let case = row.case;
        let group = row.group.unwrap_or_default();
        let published = outputs.get(&output_key(&row)).cloned().unwrap_or_else(|| {
            panic!(
                "case {case:?}: no {key} output in {settled}",
                key = output_key(&row)
            )
        });

        // The id IS the encoded triple: every field present, the group's one empty where the
        // grant names no group.
        let expected = aws_smithy_types::base64::encode(format!(
            "{endpoint_id}{SEPARATOR}{network}{SEPARATOR}{group}",
            network = row.network
        ));
        assert_eq!(
            published, expected,
            "case {case:?}: expected the Ref to be the base64 of the endpoint, the network \
             and the group, i.e. {expected:?}, got {published:?}"
        );

        // ...which is what a client decodes it as, and what the stack reports as the
        // resource's physical id.
        let decoded = decoded_triple(&published).unwrap_or_else(|why| {
            panic!("case {case:?}: the Ref {published:?} is no decodable identity: {why}")
        });
        assert_eq!(
            decoded,
            (
                endpoint_id.clone(),
                row.network.to_string(),
                group.to_string()
            ),
            "case {case:?}: expected the decoded id to carry the endpoint, the network and \
             the group, got {decoded:?}"
        );
        assert_eq!(
            physical_ids.get(row.logical_id),
            Some(&published),
            "case {case:?}: expected the stack resource to report the id its Ref published \
             ({published:?}), got {physical_ids:?}"
        );

        // No two rules of the table share one id — including the two that differ only in the
        // group they grant one network to.
        if let Some((_, other)) = seen.iter().find(|(identity, _)| *identity == published) {
            panic!(
                "case {case:?}: expected an id of its own, got the one case {other:?} already \
                 published ({published:?})"
            );
        }
        seen.push((published.clone(), case));

        // The decoded triple resolves: Amazon EC2 reports exactly one rule on the decoded
        // endpoint and network that grants it to the decoded group.
        let (decoded_endpoint, decoded_network, decoded_group) = decoded;
        let grants = reported_grants(&router, case, &decoded_endpoint, &decoded_network).await;
        let matching: Vec<&(String, String)> = grants
            .iter()
            .filter(|(group_id, _)| *group_id == decoded_group)
            .collect();
        assert_eq!(
            matching.len(),
            1,
            "case {case:?}: expected the decoded id to name exactly one rule Amazon EC2 \
             holds, got {grants:?}"
        );
        assert_eq!(
            matching[0].1,
            if row.group.is_none() { "true" } else { "false" },
            "case {case:?}: expected the rule the decoded id names to carry the grant the \
             template declared, got {grants:?}"
        );
    }
}
