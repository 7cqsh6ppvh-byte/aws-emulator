// SPDX-License-Identifier: CC0-1.0

//! Putting a web ACL in front of a protected resource the service that OWNS that resource
//! does not hold, on the emulator as it is ASSEMBLED.
//!
//! RULE: **every WAFv2 operation addressed by a protected resource's ARN answers a
//! well-formed ARN of a documented resource form whose owning service holds no such resource
//! with HTTP 400 and that answer's one fixed sentence, and binds nothing — the ASSOCIATION
//! (`AssociateWebACL`), which is the call that has to RETRIEVE the resource itself, in the
//! class the KIND of resource is refused in (the catalogue of protected-resource forms
//! carries it: `WAFNonexistentItemException` for a load balancer ARN that names no load
//! balancer, `WAFUnavailableEntityException` for the other kinds), and the reads of a binding
//! this service holds (`GetWebACLForResource`, `DisassociateWebACL`) with
//! `WAFNonexistentItemException` for every kind, the binding being what does not exist for
//! them.**
//!
//! The existence of a protected resource is the owning service's answer and nobody else's,
//! so only a cross-service suite can pin this: the web ACL and the binding are WAFv2's
//! records, while the load balancer is Elastic Load Balancing's, the user pool Amazon
//! Cognito's and the GraphQL API AppSync's — each created through its own API over the wire,
//! so every ARN below is one the owning service minted and every refusal is about a resource
//! that service really does not hold.
//!
//! The rows differ along what the rule generalises over: the KIND of protected resource
//! (three of the forms `AssociateWebACLRequest$ResourceArn` documents, each owned by a
//! different service and each addressed by its own ARN layout), which operation of the
//! association surface is called, and — for the load balancer the report named — WHICH
//! identifier of the ARN names nothing: the name, the id, or both. Each kind carries its own
//! positive control: the resource its owner really holds is bound by the same call, and the
//! web ACL's own listing reports exactly the resources that were bound.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::elbv2_zonal_shift_managed_resource::{ec2_network, elbv2_ok};
use crate::query_wire::element;

/// The Region every call below is signed for, and the one the reused EC2/ELBv2 helpers
/// address — so a resource ARN carries it and WAF asks its owner in it.
pub(crate) const REGION: &str = "us-west-2";

/// The error code and the whole message `WAFNonexistentItemException` carries: a fixed
/// sentence with no variable part, as recorded from WAF, so the message is the requirement.
pub(crate) const NONEXISTENT_ITEM: &str = "WAFNonexistentItemException";
pub(crate) const NONEXISTENT_ITEM_SENTENCE: &str =
    "AWS WAF couldn’t perform the operation because your resource doesn’t exist.";

/// The same, for `WAFUnavailableEntityException` — the class the ASSOCIATION answers for an
/// unresolvable ARN of every kind but a load balancer.
pub(crate) const UNAVAILABLE_ENTITY: &str = "WAFUnavailableEntityException";
pub(crate) const UNAVAILABLE_ENTITY_SENTENCE: &str =
    "AWS WAF couldn’t retrieve the resource that you requested. Retry your request.";

/// The Availability Zones the load balancers below are placed across: "specify subnets from
/// at least two Availability Zones" (`CreateLoadBalancerInput$Subnets`).
const ZONES: [&str; 2] = ["us-west-2a", "us-west-2b"];

/// One emulator carrying the services this rule spans over ONE shared engine: WAFv2, which
/// holds the web ACL and the bindings, and the three services that own the protected
/// resources — plus Amazon EC2, whose VPC and subnets a load balancer is placed in.
pub(crate) fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The suite exercises the services, not SigV4: every call carries a credential scope so
    // the router can name the target service, and no signature is verified.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    // Elastic Load Balancing publishes ONE endpoint for two APIs, so the Classic service is
    // the front door of the shared signing name an SDK ELBv2 client signs under and hands a
    // request naming the v2 API version to the model above. WAF asks the load balancer's
    // owner over that same transport, so without this service mounted nobody answers about a
    // load balancer at all.
    router.register_service(
        service_com_amazonaws_elasticloadbalancing_elasticloadbalancing_v7::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_wafv2_awswaf_20190729::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` whose credential scope names `signing_name`, which is what routes
/// the request here.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// Dispatch one request as it arrives on the wire, answering its status and parsed body.
async fn dispatch(
    router: &MultiServiceRouter,
    method: &str,
    signing_name: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Bytes,
) -> (u16, Value) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("authorization", authorization(signing_name));
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let response = router
        .dispatch(builder.body(body).expect("a well-formed request"))
        .await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One awsJson1_1 call of the service `signing_name`, answered with its status and body.
pub(crate) async fn json_rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target: &str,
    body: Value,
) -> (u16, Value) {
    dispatch(
        router,
        "POST",
        signing_name,
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", target),
        ],
        Bytes::from(body.to_string()),
    )
    .await
}

/// One WAFv2 call, answered with its status and parsed body.
pub(crate) async fn waf(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    json_rpc(
        router,
        "wafv2",
        &format!("AWSWAF_20190729.{operation}"),
        body,
    )
    .await
}

/// One WAFv2 call that has to succeed.
pub(crate) async fn waf_ok(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    let (status, parsed) = waf(router, operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} must answer 200, got {status} with {parsed}"
    );
    parsed
}

/// The error code of an awsJson error envelope, with any `shapeId#` prefix dropped.
fn error_code(body: &Value) -> String {
    body["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// A REGIONAL web ACL — the scope a resource that serves its traffic in one Region takes
/// (`CreateWebACLRequest$Scope`) — answered with its ARN.
pub(crate) async fn given_web_acl(router: &MultiServiceRouter, name: &str) -> String {
    let created = waf_ok(
        router,
        "CreateWebACL",
        json!({
            "Name": name,
            "Scope": "REGIONAL",
            "DefaultAction": { "Allow": {} },
            "VisibilityConfig": {
                "SampledRequestsEnabled": true,
                "CloudWatchMetricsEnabled": true,
                "MetricName": name,
            },
            "Rules": [],
        }),
    )
    .await;
    created["Summary"]["ARN"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateWebACL must answer the web ACL's ARN, got {created}"))
        .to_string()
}

/// An internal Application Load Balancer Elastic Load Balancing really holds, in a VPC of
/// its own, answered with the ARN that service assigned it.
pub(crate) async fn given_load_balancer(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    second_octet: u8,
) -> String {
    let subnets = ec2_network(router, second_octet, &ZONES).await;
    let mut params: Vec<(&str, &str)> = vec![
        ("Name", name),
        ("Type", "application"),
        ("Scheme", "internal"),
    ];
    let keys: Vec<String> = (1..=subnets.len())
        .map(|index| format!("Subnets.member.{index}"))
        .collect();
    for (key, subnet) in keys.iter().zip(&subnets) {
        params.push((key.as_str(), subnet.id.as_str()));
    }
    let created = elbv2_ok(router, case, "CreateLoadBalancer", &params).await;
    element(&created, "LoadBalancerArn")
}

/// An Amazon Cognito user pool that service really holds, answered with the ARN it assigned.
pub(crate) async fn given_user_pool(router: &MultiServiceRouter, pool_name: &str) -> String {
    let (status, created) = json_rpc(
        router,
        "cognito-idp",
        "AWSCognitoIdentityProviderService.CreateUserPool",
        json!({ "PoolName": pool_name }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateUserPool({pool_name:?}) must answer 200, got {status} with {created}"
    );
    created["UserPool"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPool must answer the pool's Arn, got {created}"))
        .to_string()
}

/// An AppSync GraphQL API that service really holds, answered with the ARN it assigned.
async fn given_graphql_api(router: &MultiServiceRouter, name: &str) -> String {
    let (status, created) = dispatch(
        router,
        "POST",
        "appsync",
        "/v1/apis",
        &[("content-type", "application/json")],
        Bytes::from(json!({ "name": name, "authenticationType": "API_KEY" }).to_string()),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateGraphqlApi({name:?}) must answer 200, got {status} with {created}"
    );
    created["graphqlApi"]["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateGraphqlApi must answer the API's arn, got {created}"))
        .to_string()
}

/// The ARN of a resource of the same kind, partition, Region and account as `arn`, naming
/// `resource` instead of the resource `arn` names.
///
/// The ARN is taken apart at its last field, the only one that identifies the resource
/// (`arn:<partition>:<service>:<region>:<account>:<resource>`), so neither the account nor
/// the Region below is a value this suite made up: both are the owning service's.
pub(crate) fn sibling_arn(arn: &str, resource: &str) -> String {
    let (prefix, _) = arn
        .rsplit_once(':')
        .unwrap_or_else(|| panic!("{arn} must be an ARN with a resource field"));
    format!("{prefix}:{resource}")
}

/// The resource field of `arn`: everything after its last `:`.
fn resource_field(arn: &str) -> &str {
    arn.rsplit_once(':')
        .unwrap_or_else(|| panic!("{arn} must be an ARN with a resource field"))
        .1
}

/// The load-balancer name and id the ARN `arn` names — the last two fields of the layout
/// `AssociateWebACLRequest$ResourceArn` documents for an Application Load Balancer,
/// `loadbalancer/app/<load-balancer-name>/<load-balancer-id>`.
fn load_balancer_identifiers(arn: &str) -> (String, String) {
    let resource = resource_field(arn);
    let fields: Vec<&str> = resource.split('/').collect();
    match fields.as_slice() {
        ["loadbalancer", "app", name, id] => ((*name).to_string(), (*id).to_string()),
        _ => panic!("{arn} must name an Application Load Balancer, its resource is {resource}"),
    }
}

/// One protected resource kind the rule is asserted over.
struct Kind {
    case: &'static str,
    /// The `ResourceType` this kind is listed under (`ResourceType`'s own value set).
    resource_type: &'static str,
    /// The class the ASSOCIATION refuses an unresolvable ARN of this kind with, which the
    /// catalogue of protected-resource forms carries per kind.
    absent_association: &'static str,
    /// A resource of this kind the service that owns it really holds.
    held: String,
    /// An ARN of the same kind, account and Region naming no resource at all.
    ghost: String,
}

/// Every operation of the association surface that is addressed by a protected resource's
/// ARN, the request body it takes for one, and the refusal class it answers an ARN whose
/// owner holds nothing with — the association write, in the class `absent_association` names
/// for this resource KIND, beside the two reads, which report the binding's absence for every
/// kind alike, so the classes are pinned across the surface rather than on one handler.
fn addressed_by_resource(
    web_acl_arn: &str,
    resource_arn: &str,
    absent_association: &'static str,
) -> Vec<(&'static str, Value, &'static str)> {
    vec![
        (
            "AssociateWebACL",
            json!({ "ResourceArn": resource_arn, "WebACLArn": web_acl_arn }),
            absent_association,
        ),
        (
            "GetWebACLForResource",
            json!({ "ResourceArn": resource_arn }),
            NONEXISTENT_ITEM,
        ),
        (
            "DisassociateWebACL",
            json!({ "ResourceArn": resource_arn }),
            NONEXISTENT_ITEM,
        ),
    ]
}

/// The resource ARNs the web ACL `web_acl_arn` is reported as being in front of, of
/// `resource_type`.
pub(crate) async fn listed_resources(
    router: &MultiServiceRouter,
    web_acl_arn: &str,
    resource_type: &str,
) -> Vec<String> {
    let listed = waf_ok(
        router,
        "ListResourcesForWebACL",
        json!({ "WebACLArn": web_acl_arn, "ResourceType": resource_type }),
    )
    .await;
    listed["ResourceArns"]
        .as_array()
        .unwrap_or_else(|| panic!("ListResourcesForWebACL answers ResourceArns, got {listed}"))
        .iter()
        .map(|arn| {
            arn.as_str()
                .unwrap_or_else(|| panic!("ListResourcesForWebACL answers ARNs, got {arn}"))
                .to_string()
        })
        .collect()
}

/// Assert that `operation` refuses `body` with the class `expected_code` and that class's own
/// fixed sentence.
pub(crate) async fn refused_as(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: Value,
    expected_code: &str,
) {
    let expected_sentence = match expected_code {
        UNAVAILABLE_ENTITY => UNAVAILABLE_ENTITY_SENTENCE,
        _ => NONEXISTENT_ITEM_SENTENCE,
    };
    let (status, refusal) = waf(router, operation, body).await;
    assert_eq!(
        status, 400,
        "case {case:?}: {operation} must answer HTTP 400, got {status} with {refusal}"
    );
    assert_eq!(
        error_code(&refusal),
        expected_code,
        "case {case:?}: {operation} must answer {expected_code}, got {refusal}"
    );
    assert_eq!(
        refusal["Message"].as_str(),
        Some(expected_sentence),
        "case {case:?}: {operation} must carry that class's own sentence, got {refusal}"
    );
}

/// Across three kinds of protected resource, each owned by a different service: the resource
/// its owner holds is bound, and an ARN of the same kind naming no resource is refused by the
/// association write in the class its KIND carries — the terminal nonexistent-resource one
/// for a load balancer, the retrieval one for the other two — and by both reads as a binding
/// that does not exist, leaving the web ACL in front of exactly the resources that were bound.
#[tokio::test]
async fn an_arn_no_owning_service_holds_is_refused_across_the_association_surface() {
    let router = emulator();
    let web_acl = given_web_acl(&router, "fronting-acl").await;

    // One resource per kind, created through the API of the service that OWNS it, and one
    // ghost ARN per kind: the held resource's own ARN with its identifier replaced by one
    // that service never handed out.
    let load_balancer = given_load_balancer(&router, "an Application Load Balancer", "held-alb", 91)
        .await;
    let user_pool = given_user_pool(&router, "held-pool").await;
    let graphql_api = given_graphql_api(&router, "held-api").await;
    let kinds = [
        Kind {
            case: "an Application Load Balancer",
            resource_type: "APPLICATION_LOAD_BALANCER",
            absent_association: NONEXISTENT_ITEM,
            ghost: sibling_arn(&load_balancer, "loadbalancer/app/ghost-alb/0123456789abcdef"),
            held: load_balancer,
        },
        Kind {
            case: "an Amazon Cognito user pool",
            resource_type: "COGNITO_USER_POOL",
            absent_association: UNAVAILABLE_ENTITY,
            // A pool id of the layout Amazon Cognito mints them in — `<region>_<suffix>`,
            // which is also what `DescribeUserPool$UserPoolId` accepts — naming no pool.
            ghost: sibling_arn(&user_pool, &format!("userpool/{REGION}_ghostPool1")),
            held: user_pool,
        },
        Kind {
            case: "an AppSync GraphQL API",
            resource_type: "APPSYNC",
            absent_association: UNAVAILABLE_ENTITY,
            // An API id of the 26-character layout AppSync mints them in, naming no API.
            ghost: sibling_arn(&graphql_api, "apis/ghostapizzzzzzzzzzzzzzzzzz"),
            held: graphql_api,
        },
    ];

    for kind in &kinds {
        let case = kind.case;
        assert_ne!(
            kind.ghost, kind.held,
            "case {case:?}: the ghost ARN must name another resource than the held one"
        );

        // The positive control: the resource its owner really holds is bound by the very
        // call the ghost is refused by, and WAF reports that web ACL for it.
        let associated = waf_ok(
            &router,
            "AssociateWebACL",
            json!({ "ResourceArn": &kind.held, "WebACLArn": &web_acl }),
        )
        .await;
        assert!(
            associated.is_null()
                || associated
                    .as_object()
                    .is_some_and(|members| members.is_empty()),
            "case {case:?}: AssociateWebACL models a response with no members, got {associated}"
        );
        let reported = waf_ok(
            &router,
            "GetWebACLForResource",
            json!({ "ResourceArn": &kind.held }),
        )
        .await;
        assert_eq!(
            reported["WebACL"]["ARN"].as_str(),
            Some(web_acl.as_str()),
            "case {case:?}: WAF must report the web ACL {web_acl} for the held resource, \
             got {reported}"
        );

        // The ghost ARN: every operation addressed by a protected resource's ARN refuses it,
        // each in the class its own standpoint calls for.
        for (operation, body, expected) in
            addressed_by_resource(&web_acl, &kind.ghost, kind.absent_association)
        {
            refused_as(&router, case, operation, body, expected).await;
        }

        // Nothing was bound to the ghost: the web ACL is in front of exactly the resource of
        // this kind that really exists.
        let listed = listed_resources(&router, &web_acl, kind.resource_type).await;
        assert_eq!(
            listed,
            vec![kind.held.clone()],
            "case {case:?}: the web ACL must be in front of only the held resource, \
             got {listed:?}"
        );
    }
}

/// Which identifier of the ARN names nothing does not change the answer: a load balancer ARN
/// with an unused name, an unused id, or both is refused by the association as a resource that
/// does not exist, and the load balancer that really exists keeps its binding across every
/// refusal.
#[tokio::test]
async fn any_unused_identifier_in_a_load_balancer_arn_is_refused_the_same_way() {
    let router = emulator();
    let web_acl = given_web_acl(&router, "identifier-acl").await;
    let case = "an Application Load Balancer";
    let held = given_load_balancer(&router, case, "identified-alb", 92).await;
    let (name, id) = load_balancer_identifiers(&held);

    waf_ok(
        &router,
        "AssociateWebACL",
        json!({ "ResourceArn": &held, "WebACLArn": &web_acl }),
    )
    .await;

    // The held load balancer's own identifiers, with one or both replaced by a value Elastic
    // Load Balancing never handed out — a name no load balancer carries, and an id of the
    // same 16 hexadecimal digits the service mints ids in.
    let unused_name = format!("ghost-{name}");
    let unused_id = "fedcba9876543210";
    for (row, ghost_name, ghost_id) in [
        ("an unused name and an unused id", unused_name.as_str(), unused_id),
        ("the held name and an unused id", name.as_str(), unused_id),
        ("an unused name and the held id", unused_name.as_str(), id.as_str()),
    ] {
        let ghost = sibling_arn(&held, &format!("loadbalancer/app/{ghost_name}/{ghost_id}"));
        assert_ne!(
            ghost, held,
            "case {row:?}: the ghost ARN must name another load balancer than the held one"
        );
        refused_as(
            &router,
            row,
            "AssociateWebACL",
            json!({ "ResourceArn": &ghost, "WebACLArn": &web_acl }),
            NONEXISTENT_ITEM,
        )
        .await;
        // The refusal changed nothing: the binding the held load balancer carries is still
        // the one that was written, and the ghost carries none.
        let listed = listed_resources(&router, &web_acl, "APPLICATION_LOAD_BALANCER").await;
        assert_eq!(
            listed,
            vec![held.clone()],
            "case {row:?}: a refused association must leave the bindings alone, got {listed:?}"
        );
    }
}
