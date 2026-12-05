// SPDX-License-Identifier: CC0-1.0

//! Putting a web ACL in front of a protected resource whose OWNING service holds no such
//! resource, across the KINDS of resource WAFv2 asks an owner about, on the emulator as it
//! is assembled.
//!
//! RULE: **which refusal WAFv2 answers for a protected resource that is not there follows
//! from the CALL and not from the kind of resource the ARN names: the association
//! (`AssociateWebACL`), the call that has to RETRIEVE the resource itself, answers HTTP 400
//! `WAFUnavailableEntityException` for every documented resource form whose owning service
//! reports that it holds no such resource — however that service words the report — while
//! the reads of a binding WAFv2 itself holds (`GetWebACLForResource`,
//! `DisassociateWebACL`) answer HTTP 400 `WAFNonexistentItemException`, and nothing is
//! bound either way.**
//!
//! The existence of a protected resource is the owning service's answer and nobody else's,
//! so only a cross-service suite can pin this. The rows differ along the dimension the rule
//! generalises over: the KIND of protected resource — four of the forms
//! `AssociateWebACLRequest$ResourceArn` documents, each owned by a different service, each
//! addressed by its own ARN layout and resolved by that service's own read (an API Gateway
//! REST API stage, an App Runner service, an Amazon EC2 Verified Access instance and a
//! Bedrock AgentCore gateway). The load balancer, the user pool and the GraphQL API are
//! pinned by the suite beside this one
//! (`wafv2_association_with_a_resource_no_owner_holds`), so together the two cover every
//! form this emulator has an owner's read to ask with.
//!
//! The Verified Access instance carries the positive control for the whole table: the
//! instance Amazon EC2 really holds is bound by the same call and reads back, so a refusal
//! here is about the resource being absent and not about its kind. It is also the one form
//! whose owner reports an identifier it holds nothing for by an ERROR rather than by an
//! empty report, which is why it is the control: a reading of that report that misses the
//! answer binds a web ACL in front of a resource that does not exist.
//!
//! The web ACL's own absence is the last row: with the resource really there, a `WebACLArn`
//! naming no web ACL is still `WAFNonexistentItemException`, so the two classes stay
//! distinct inside the one handler.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The Region every call below is signed for, and the one each resource ARN carries — so
/// WAF asks each owner in the Region the resource lives in.
const REGION: &str = "us-west-2";

/// The ec2Query API version every EC2 call in this crate names.
const EC2_API_VERSION: &str = "2016-11-15";

/// The error code and the whole message `WAFUnavailableEntityException` carries: a fixed
/// sentence with no variable part, as recorded from WAF, so the message is the requirement.
const UNAVAILABLE_ENTITY: &str = "WAFUnavailableEntityException";
const UNAVAILABLE_ENTITY_SENTENCE: &str =
    "AWS WAF couldn’t retrieve the resource that you requested. Retry your request.";

/// The same, for `WAFNonexistentItemException` — the class the READS of a binding answer,
/// and the one a `WebACLArn` naming no web ACL answers.
const NONEXISTENT_ITEM: &str = "WAFNonexistentItemException";
const NONEXISTENT_ITEM_SENTENCE: &str =
    "AWS WAF couldn’t perform the operation because your resource doesn’t exist.";

/// One emulator carrying WAFv2 — which holds the web ACL and the bindings — and the four
/// services that own the protected resources below, all over ONE shared engine, as the
/// assembled emulator mounts them. Without an owner mounted nobody answers about its
/// resource at all.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The suite exercises the services, not SigV4: every call carries a credential scope so
    // the router can name the target service, and no signature is verified.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_apigateway_backplanecontrolservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_apprunner_apprunner::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_wafv2_awswaf_20190729::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` whose credential scope names `signing_name`, which is what routes
/// the request to that service.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One awsJson1_1 call of the service `signing_name`, answered with its status and body.
async fn json_rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target: &str,
    body: Value,
) -> (u16, Value) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host)
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", target)
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One WAFv2 call, answered with its status and parsed body.
async fn waf(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    json_rpc(
        router,
        "wafv2",
        &format!("AWSWAF_20190729.{operation}"),
        body,
    )
    .await
}

/// One WAFv2 call that has to succeed.
async fn waf_ok(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    let (status, parsed) = waf(router, operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} must answer 200, got {status} with {parsed}"
    );
    parsed
}

/// One WAFv2 call that has to be refused with HTTP 400, `code` and `sentence`.
async fn waf_refused(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: Value,
    code: &str,
    sentence: &str,
) {
    let (status, parsed) = waf(router, operation, body).await;
    assert_eq!(
        status, 400,
        "case {case:?}: {operation} must answer 400 {code}, got {status} with {parsed}"
    );
    assert_eq!(
        error_code(&parsed),
        code,
        "case {case:?}: {operation} must answer the {code} class, got {parsed}"
    );
    assert_eq!(
        parsed["Message"].as_str(),
        Some(sentence),
        "case {case:?}: {operation} must carry the {code} sentence, got {parsed}"
    );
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

/// One ec2Query action that has to succeed, answered with its XML body.
async fn ec2_ok(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version={EC2_API_VERSION}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let host = format!("ec2.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("ec2"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "setup: EC2 {action} must answer 200, got {status} with {text}"
    );
    text
}

/// A REGIONAL web ACL — the scope a resource that serves its traffic in one Region takes
/// (`CreateWebACLRequest$Scope`) — answered with its ARN.
async fn given_web_acl(router: &MultiServiceRouter, name: &str) -> String {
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

/// The resource ARNs the web ACL `web_acl_arn` is reported as being in front of, of
/// `resource_type`.
async fn listed_resources(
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
        .unwrap_or_else(|| panic!("ListResourcesForWebACL must answer ResourceArns, got {listed}"))
        .iter()
        .map(|arn| {
            arn.as_str()
                .unwrap_or_else(|| panic!("a listed resource must be an ARN string, got {arn}"))
                .to_string()
        })
        .collect()
}

/// The web ACL `GetWebACLForResource` reports for `resource_arn`, or `None` when it reports
/// a null web ACL — "if there is no associated resource, WAF returns a null web ACL"
/// (`GetWebACLForResourceResponse$WebACL`).
async fn web_acl_for_resource(router: &MultiServiceRouter, resource_arn: &str) -> Option<Value> {
    let reported = waf_ok(
        router,
        "GetWebACLForResource",
        json!({ "ResourceArn": resource_arn }),
    )
    .await;
    reported
        .get("WebACL")
        .filter(|web_acl| !web_acl.is_null())
        .cloned()
}

/// One row of the table: a protected-resource KIND, with a well-formed ARN of that kind
/// whose owning service holds nothing.
struct Row {
    case: &'static str,
    /// The `ResourceType` this kind is listed under (`ResourceType`'s own value set), which
    /// is also how a listing selects it.
    resource_type: &'static str,
    /// An ARN of the documented layout for this kind naming a resource nothing created.
    ghost: String,
}

/// Every ARN layout below is the one `AssociateWebACLRequest$ResourceArn` publishes for that
/// kind ("the ARN must be in one of the following formats"), written out with the account
/// this emulator mints ARNs for and the Region every call is signed for — so each ARN is one
/// the owning service could have minted and none of them is a value this suite invented a
/// format for.
fn rows(account: &str) -> Vec<Row> {
    vec![
        Row {
            case: "an API Gateway REST API stage of an API nothing created",
            resource_type: "API_GATEWAY",
            // `arn:partition:apigateway:region::/restapis/<api-id>/stages/<stage-name>`
            ghost: format!("arn:aws:apigateway:{REGION}::/restapis/a1b2c3d4e5/stages/prod"),
        },
        Row {
            case: "an App Runner service nothing created",
            resource_type: "APP_RUNNER_SERVICE",
            // `arn:partition:apprunner:region:account-id:service/<name>/<id>`
            ghost: format!(
                "arn:aws:apprunner:{REGION}:{account}:service/never-created/\
                 8fe1e10304f44ed3a03a4b0b1aa7d4a0"
            ),
        },
        Row {
            case: "a Verified Access instance nothing created",
            resource_type: "VERIFIED_ACCESS_INSTANCE",
            // `arn:partition:ec2:region:account-id:verified-access-instance/<instance-id>`
            ghost: format!(
                "arn:aws:ec2:{REGION}:{account}:verified-access-instance/vai-0ce000c0b7643abcd"
            ),
        },
        Row {
            case: "a Bedrock AgentCore gateway nothing created",
            resource_type: "AGENTCORE_GATEWAY",
            // `arn:partition:bedrock-agentcore:region:account-id:gateway/<gateway-id>`
            ghost: format!(
                "arn:aws:bedrock-agentcore:{REGION}:{account}:gateway/never-created-abcdef0123"
            ),
        },
    ]
}

/// The association refuses a resource its owner does not hold with the unavailable-entity
/// class for EVERY kind WAF can ask an owner about, the binding reads refuse the same ARN
/// with the nonexistent-item class, and the resource its owner DOES hold binds.
#[tokio::test]
async fn an_absent_protected_resource_is_refused_the_same_way_whatever_kind_it_is() {
    let router = emulator();
    let account = ::engine::emulator_account_id();
    let web_acl_arn = given_web_acl(&router, "kind-spanning-acl").await;

    for row in rows(account) {
        let case = row.case;
        waf_refused(
            &router,
            case,
            "AssociateWebACL",
            json!({ "ResourceArn": &row.ghost, "WebACLArn": &web_acl_arn }),
            UNAVAILABLE_ENTITY,
            UNAVAILABLE_ENTITY_SENTENCE,
        )
        .await;
        for read in ["GetWebACLForResource", "DisassociateWebACL"] {
            waf_refused(
                &router,
                case,
                read,
                json!({ "ResourceArn": &row.ghost }),
                NONEXISTENT_ITEM,
                NONEXISTENT_ITEM_SENTENCE,
            )
            .await;
        }
        // A refused association bound nothing: the web ACL is in front of no resource of
        // that kind.
        let listed = listed_resources(&router, &web_acl_arn, row.resource_type).await;
        assert!(
            listed.is_empty(),
            "case {case:?}: a refused association must bind nothing, yet the web ACL is \
             reported in front of {listed:?}"
        );
    }

    // The positive control, on the kind whose owner reports an identifier it holds nothing
    // for by an error rather than by an empty report: the instance Amazon EC2 really holds
    // is bound by the same call and the binding reads back.
    let created = ec2_ok(&router, "CreateVerifiedAccessInstance", &[]).await;
    let instance_id = element(&created, "verifiedAccessInstanceId");
    let held =
        format!("arn:aws:ec2:{REGION}:{account}:verified-access-instance/{instance_id}");
    assert!(
        web_acl_for_resource(&router, &held).await.is_none(),
        "an instance nothing was put in front of must report a null web ACL"
    );
    waf_ok(
        &router,
        "AssociateWebACL",
        json!({ "ResourceArn": &held, "WebACLArn": &web_acl_arn }),
    )
    .await;
    let bound = web_acl_for_resource(&router, &held)
        .await
        .expect("the instance must report the web ACL put in front of it");
    assert_eq!(
        bound["ARN"].as_str(),
        Some(web_acl_arn.as_str()),
        "the instance must report the web ACL it was bound to, got {bound}"
    );
    let listed = listed_resources(&router, &web_acl_arn, "VERIFIED_ACCESS_INSTANCE").await;
    assert_eq!(
        listed,
        vec![held.clone()],
        "the web ACL must list the instance it is in front of, got {listed:?}"
    );

    // WAFv2's OWN missing resource keeps its own class: with the protected resource really
    // there, a `WebACLArn` naming no web ACL is the nonexistent-item refusal.
    let ghost_web_acl = format!("{web_acl_arn}-nothing");
    waf_refused(
        &router,
        "a WebACLArn naming no web ACL",
        "AssociateWebACL",
        json!({ "ResourceArn": &held, "WebACLArn": &ghost_web_acl }),
        NONEXISTENT_ITEM,
        NONEXISTENT_ITEM_SENTENCE,
    )
    .await;

    // And the binding that WAS written is the one the reads report, until it is taken away.
    waf_ok(
        &router,
        "DisassociateWebACL",
        json!({ "ResourceArn": &held }),
    )
    .await;
    assert!(
        web_acl_for_resource(&router, &held).await.is_none(),
        "a disassociated instance must report a null web ACL"
    );
    let listed = listed_resources(&router, &web_acl_arn, "VERIFIED_ACCESS_INSTANCE").await;
    assert!(
        listed.is_empty(),
        "the web ACL must list no instance after the binding was taken away, got {listed:?}"
    );
}
